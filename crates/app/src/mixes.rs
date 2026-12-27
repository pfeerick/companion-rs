//! The mixes table. It shows the model selected on the simulated radio, and
//! sends changes back to it.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        table::{Column, DataTable, TableDelegate, TableEvent, TableState},
        v_flex,
    },
    prelude::*,
    *,
};
use model::{
    Amount, MAX_CHANNELS, MAX_MIXES, Mix, MixChange, Model, Multiplex, NAME_LENGTH, SdCard, label,
};

use crate::{
    radio::{RadioView, sd_card},
    session::{self, Saved, Sent},
};

actions!(mixes, [EditCell, CancelEdit]);

/// How often to look for changes made on the radio.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Channel,
    Multiplex,
    Source,
    Weight,
    Offset,
    Switch,
    Name,
}

const FIELDS: [(Field, &str, f32); 7] = [
    (Field::Channel, "Channel", 84.),
    (Field::Multiplex, "Multiplex", 104.),
    (Field::Source, "Source", 100.),
    (Field::Weight, "Weight", 84.),
    (Field::Offset, "Offset", 84.),
    (Field::Switch, "Switch", 90.),
    (Field::Name, "Name", 104.),
];

#[derive(Clone, Debug, PartialEq)]
enum Edit {
    Change(MixChange),
    Channel(u8),
}

/// An entry in a cell's menu.
struct Choice {
    label: SharedString,
    edit: Edit,
}

/// The menus' contents, which depend on the model.
struct Choices {
    channels: Rc<[Choice]>,
    multiplex: Rc<[Choice]>,
    sources: Rc<[Choice]>,
    switches: Rc<[Choice]>,
}

impl Choices {
    fn new(model: &Model, inputs: &[(u32, String)]) -> Self {
        let choice = |label: String, edit| Choice {
            label: label.into(),
            edit,
        };
        Self {
            channels: (1..=MAX_CHANNELS)
                .map(|n| choice(format!("CH{n}"), Edit::Channel(n)))
                .collect(),
            multiplex: Multiplex::ALL
                .iter()
                .map(|&m| choice(m.label().into(), Edit::Change(MixChange::Multiplex(m))))
                .collect(),
            sources: model
                .sources()
                .into_iter()
                .map(|s| {
                    choice(
                        label::source(&s, inputs),
                        Edit::Change(MixChange::Source(s)),
                    )
                })
                .collect(),
            switches: model
                .switches()
                .into_iter()
                .map(|s| choice(label::switch(&s), Edit::Change(MixChange::Switch(s))))
                .collect(),
        }
    }

    fn of(&self, field: Field) -> Option<Rc<[Choice]>> {
        match field {
            Field::Channel => Some(self.channels.clone()),
            Field::Multiplex => Some(self.multiplex.clone()),
            Field::Source => Some(self.sources.clone()),
            Field::Switch => Some(self.switches.clone()),
            Field::Weight | Field::Offset | Field::Name => None,
        }
    }
}

/// The text to start editing with, for cells that are typed in.
fn editable(mix: &Mix, field: Field) -> Option<String> {
    match field {
        Field::Weight => Some(mix.weight.text()),
        Field::Offset => Some(mix.offset.text()),
        Field::Name => Some(mix.name.clone()),
        _ => None,
    }
}

/// Reads typed text, or says why it is not valid.
fn typed(field: Field, text: &str) -> Result<MixChange, String> {
    match field {
        Field::Weight => Amount::parse(text).map(MixChange::Weight),
        Field::Offset => Amount::parse(text).map(MixChange::Offset),
        // The radio counts bytes, so accented letters take up more.
        Field::Name if text.trim().len() > NAME_LENGTH => {
            Err(format!("Use at most {NAME_LENGTH} characters"))
        }
        Field::Name => Ok(MixChange::Name(text.trim().into())),
        _ => Err("Choose this from its menu".into()),
    }
}

struct Editing {
    mix: u64,
    field: Field,
    input: Entity<InputState>,
    error: Option<String>,
    _events: Subscription,
}

pub struct Mixes {
    model: Model,
    /// The model's mixes, read again after every change.
    rows: Vec<Mix>,
    /// Identifies each row while others come and go.
    ids: Vec<u64>,
    next_id: u64,
    inputs: Vec<(u32, String)>,
    choices: Choices,
    editing: Option<Editing>,
}

type Table = TableState<Mixes>;

impl Mixes {
    fn new(model: Model) -> Self {
        let rows = model.mixes();
        let inputs = model.inputs();
        let next_id = rows.len() as u64;
        Self {
            choices: Choices::new(&model, &inputs),
            ids: (0..next_id).collect(),
            next_id,
            model,
            rows,
            inputs,
            editing: None,
        }
    }

    fn text(&self, row: usize, field: Field) -> String {
        let mix = &self.rows[row];
        let amount = |amount: &Amount| match amount {
            Amount::Percent(number) => format!("{number}%"),
            Amount::Source(_) => amount.text(),
        };
        match field {
            Field::Channel => format!("CH{}", mix.channel),
            Field::Multiplex => mix.multiplex.label().into(),
            Field::Source => label::source(&mix.source, &self.inputs),
            Field::Weight => amount(&mix.weight),
            Field::Offset => amount(&mix.offset),
            Field::Switch => label::switch(&mix.switch),
            Field::Name => mix.name.clone(),
        }
    }

    /// Applies an edit. Returns the mix's row, which a new channel changes.
    fn apply(&mut self, id: u64, edit: Edit) -> Option<usize> {
        let mut row = self.ids.iter().position(|&i| i == id)?;
        match edit {
            Edit::Change(change) => self.model.change_mix(row, change),
            Edit::Channel(channel) => {
                let to = self.model.set_mix_channel(row, channel);
                self.ids.remove(row);
                self.ids.insert(to, id);
                row = to;
            }
        }
        self.rows = self.model.mixes();
        Some(row)
    }

    /// Adds a mix to the channel of the row `after`, or of the last row.
    fn add(&mut self, after: Option<usize>) -> usize {
        let channel = after
            .and_then(|row| self.rows.get(row))
            .or(self.rows.last())
            .map_or(1, |mix| mix.channel);
        let row = self.model.add_mix(channel, after);
        self.ids.insert(row, self.next_id);
        self.next_id += 1;
        self.rows = self.model.mixes();
        row
    }

    fn remove(&mut self, row: usize) {
        self.model.remove_mix(row);
        self.ids.remove(row);
        self.rows = self.model.mixes();
    }

    fn begin_edit(
        table: &mut Table,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Table>,
    ) {
        let mixes = table.delegate();
        let (Some(mix), Some(&(field, ..))) = (mixes.rows.get(row), FIELDS.get(col)) else {
            return;
        };
        let Some(text) = editable(mix, field) else {
            return;
        };
        let id = mixes.ids[row];
        let input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let events = cx.subscribe_in(&input, window, move |table, input, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    if Self::commit(table, input, cx) {
                        Self::end_edit(table, window, cx);
                    }
                }
                // Leaving the cell keeps a valid value and drops an invalid one.
                InputEvent::Blur => {
                    Self::commit(table, input, cx);
                    table.delegate_mut().editing = None;
                    cx.notify();
                }
                InputEvent::Change => {
                    if let Some(editing) = &mut table.delegate_mut().editing {
                        editing.error = None;
                    }
                    cx.notify();
                }
                InputEvent::Focus => {}
            }
        });
        table.delegate_mut().editing = Some(Editing {
            mix: id,
            field,
            input: input.clone(),
            error: None,
            _events: events,
        });
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    /// Keeps what was typed, if it is valid.
    fn commit(table: &mut Table, input: &Entity<InputState>, cx: &mut Context<Table>) -> bool {
        let text = input.read(cx).value();
        let mixes = table.delegate_mut();
        let Some(editing) = mixes.editing.as_ref().filter(|e| e.input == *input) else {
            return false;
        };
        let (id, field) = (editing.mix, editing.field);
        let Some(row) = mixes.ids.iter().position(|&i| i == id) else {
            return false;
        };
        // Leaving a value alone always works, even one that can't be typed.
        let unchanged = editable(&mixes.rows[row], field).is_some_and(|old| old == *text);
        let error = if unchanged {
            None
        } else {
            typed(field, &text)
                .map(|change| mixes.apply(id, Edit::Change(change)))
                .err()
        };
        let valid = error.is_none();
        if let Some(editing) = &mut mixes.editing {
            editing.error = error;
        }
        cx.notify();
        valid
    }

    fn end_edit(table: &mut Table, window: &mut Window, cx: &mut Context<Table>) {
        table.delegate_mut().editing = None;
        table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

impl TableDelegate for Mixes {
    fn columns_count(&self, _: &App) -> usize {
        FIELDS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (field, name, width) = FIELDS[col];
        let column = Column::new(name, name).width(px(width)).movable(false);
        match field {
            Field::Weight | Field::Offset => column.text_right(),
            _ => column,
        }
    }

    fn render_tr(&mut self, row: usize, _: &mut Window, _: &mut Context<Table>) -> Stateful<Div> {
        match self.ids.get(row) {
            Some(&id) => div().id(("mix", id)),
            None => div().id(("empty", row)),
        }
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        (row < self.rows.len()).then(|| self.text(row, FIELDS[col].0).into())
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) -> impl IntoElement {
        let id = self.ids[row];
        let (field, label, _) = FIELDS[col];

        if let Some(editing) = self
            .editing
            .as_ref()
            .filter(|e| e.mix == id && e.field == field)
        {
            return div()
                .id("cell-editor")
                .key_context("MixCellEditor")
                .w_full()
                .on_action(cx.listener(|table, _: &CancelEdit, window, cx| {
                    Mixes::end_edit(table, window, cx);
                }))
                .when(editing.error.is_some(), |this| {
                    this.border_1().border_color(cx.theme().danger)
                })
                .child(
                    Input::new(&editing.input)
                        .xsmall()
                        .aria_label(label)
                        .bordered(false),
                )
                .into_any_element();
        }

        let text = self.text(row, field);
        let Some(choices) = self.choices.of(field) else {
            return div().child(text).into_any_element();
        };
        let table = cx.entity().downgrade();
        Button::new((label, id as usize))
            .ghost()
            .xsmall()
            .label(text.clone())
            .accessibility_label(format!("{label}: {text}"))
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                (0..choices.len()).fold(menu, |menu, index| {
                    let (table, choices) = (table.clone(), choices.clone());
                    let label = choices[index].label.clone();
                    let checked = label == text;
                    menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                        move |_, _, cx| {
                            let edit = choices[index].edit.clone();
                            let _ = table.update(cx, |table, cx| {
                                if let Some(row) = table.delegate_mut().apply(id, edit) {
                                    // The mix may have moved with its channel.
                                    table.set_selected_cell(row, col, cx);
                                }
                                cx.notify();
                            });
                        },
                    ))
                })
            })
            .into_any_element()
    }
}

enum Notice {
    Info(String),
    Problem(String),
}

pub struct MixesView {
    table: Entity<Table>,
    radio: Entity<RadioView>,
    card: Option<SdCard>,
    /// The model as it was read from the card. The table has the edited one.
    saved: Option<Saved>,
    /// What the last look at the card found, if it was new.
    found: Option<Saved>,
    notice: Option<Notice>,
    /// The mixes also changed on the radio, so sending would undo that.
    conflict: bool,
    sending: Option<Task<()>>,
    _watch: Task<()>,
    _events: [Subscription; 3],
}

impl MixesView {
    pub fn new(radio: Entity<RadioView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = cx.new(|cx| {
            TableState::new(Mixes::new(Model::parse("")), window, cx)
                .cell_selectable(true)
                .col_movable(false)
                .sortable(false)
        });
        let events = [
            cx.subscribe_in(&table, window, |_, table, event, window, cx| {
                if let TableEvent::DoubleClickedCell(row, col) = *event {
                    table.update(cx, |table, cx| {
                        Mixes::begin_edit(table, row, col, window, cx)
                    });
                }
            }),
            cx.observe(&table, |_, _, cx| cx.notify()),
            cx.observe(&radio, |_, _, cx| cx.notify()),
        ];
        let card = sd_card().ok().map(SdCard::new);
        Self {
            _watch: Self::watch(card.clone(), cx),
            table,
            radio,
            card,
            saved: None,
            found: None,
            notice: None,
            conflict: false,
            sending: None,
            _events: events,
        }
    }

    /// Follows changes made on the radio.
    fn watch(card: Option<SdCard>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let Some(card) = card else { return };
            loop {
                cx.background_executor().timer(WATCH_INTERVAL).await;
                let card = card.clone();
                let read = cx
                    .background_executor()
                    .spawn(async move { Saved::read(&card) });
                // Until the radio has started for the first time, there is no
                // model to read.
                let found = read.await.ok();
                if this.update(cx, |this, cx| this.look(found, cx)).is_err() {
                    return;
                }
            }
        })
    }

    fn look(&mut self, found: Option<Saved>, cx: &mut Context<Self>) {
        if self.sending.is_some() || self.table.read(cx).delegate().editing.is_some() {
            self.found = None;
            return;
        }
        let found = found.filter(|found| self.saved.as_ref() != Some(found));
        // The radio writes a file bit by bit, so wait until it stays the same.
        let settled = found.is_some() && found == self.found;
        self.found = found;
        if !settled {
            return;
        }
        if !self.is_changed(cx) {
            if let Some(found) = self.found.take() {
                self.load(found, cx);
            }
            return;
        }
        let (Some(saved), Some(found)) = (&self.saved, &self.found) else {
            return;
        };
        if saved.path != found.path {
            self.notice = Some(Notice::Info(
                "The radio has another model selected. Send or discard your changes to see it."
                    .into(),
            ));
            cx.notify();
        } else if !found.model.same_mixes(&saved.model) {
            self.warn_of_conflict(cx);
        }
    }

    fn warn_of_conflict(&mut self, cx: &mut Context<Self>) {
        self.conflict = true;
        self.notice = Some(Notice::Problem(
            "The mixes also changed on the radio. Discard your changes, or overwrite the radio's."
                .into(),
        ));
        cx.notify();
    }

    fn is_changed(&self, cx: &App) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.model != self.table.read(cx).delegate().model)
    }

    /// Shows a model, dropping any changes.
    fn load(&mut self, saved: Saved, cx: &mut Context<Self>) {
        self.notice = None;
        self.conflict = false;
        let model = saved.model.clone();
        self.change(cx, |table, cx| {
            *table.delegate_mut() = Mixes::new(model);
            table.clear_selection(cx);
        });
        self.saved = Some(saved);
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.saved.take() {
            self.load(saved, cx);
        }
    }

    /// Restarts the radio with the edited mixes.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(card), Some(saved)) = (self.card.clone(), self.saved.clone()) else {
            return;
        };
        let edited = self.table.read(cx).delegate().model.clone();
        let overwrite = self.conflict;
        // Off first: a running radio would not read the file again, and might
        // write over it.
        let stopped = self.radio.update(cx, |radio, cx| radio.stop(cx));
        self.notice = None;
        self.sending = Some(cx.spawn_in(window, async move |this, cx| {
            stopped.await;
            let sent = cx
                .background_executor()
                .spawn(async move { session::send(&card, &saved, &edited, overwrite) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = None;
                this.radio.update(cx, |radio, cx| radio.start(window, cx));
                match sent {
                    Sent::Done { saved, selected } => {
                        this.load(saved, cx);
                        this.notice = Some(Notice::Info(if selected {
                            "Sent. The radio restarted with your changes.".into()
                        } else {
                            "Saved, but the radio has another model selected.".into()
                        }));
                    }
                    Sent::Conflict => this.warn_of_conflict(cx),
                    Sent::Failed(error) => {
                        this.notice = Some(Notice::Problem(format!("Not sent: {error}")));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn selected(&self, cx: &App) -> Option<usize> {
        let table = self.table.read(cx);
        table
            .selected_cell()
            .map(|(row, _)| row)
            .or_else(|| table.selected_row())
            .filter(|&row| row < table.delegate().rows.len())
    }

    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Table, &mut Context<Table>)) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().editing = None;
            change(table, cx);
            table.refresh(cx);
            cx.notify();
        });
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected(cx);
        self.change(cx, |table, cx| {
            let row = table.delegate_mut().add(selected);
            table.set_selected_cell(row, 0, cx);
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected(cx) else { return };
        self.change(cx, |table, cx| {
            table.delegate_mut().remove(row);
            match table.delegate().rows.len() {
                0 => table.clear_selection(cx),
                len => table.set_selected_cell(row.min(len - 1), 0, cx),
            }
        });
    }

    /// The model's name and file, and whether it has unsent changes.
    fn subtitle(&self, cx: &App) -> String {
        match &self.saved {
            None if self.card.is_none() => "The simulated SD card can't be opened".into(),
            None => "Waiting for the radio…".into(),
            Some(saved) => {
                let name = saved.model.name();
                if self.is_changed(cx) {
                    format!("{name}, not sent yet")
                } else {
                    let file = saved.path.file_name().unwrap_or_default();
                    format!("{name} ({})", file.display())
                }
            }
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.is_changed(cx);
        let locked = self.saved.is_none() || self.sending.is_some();
        let count = self.table.read(cx).delegate().rows.len();
        h_flex()
            .gap_2()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Mixes"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.subtitle(cx)),
            )
            .child(
                Button::new("add-mix")
                    .small()
                    .label("Add")
                    .disabled(locked || count >= MAX_MIXES)
                    .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
            )
            .child(
                Button::new("delete-mix")
                    .small()
                    .label("Delete")
                    .disabled(locked || self.selected(cx).is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
            )
            .child(
                Button::new("discard")
                    .small()
                    .label("Discard changes")
                    .disabled(locked || !changed)
                    .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
            )
            .child(
                Button::new("send")
                    .small()
                    .primary()
                    .label(if self.conflict {
                        "Overwrite radio"
                    } else {
                        "Send to radio"
                    })
                    .disabled(locked || !changed || self.radio.read(cx).is_busy())
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
    }

    fn render_message(&self, cx: &App) -> impl IntoElement {
        let mixes = self.table.read(cx).delegate();
        let error = mixes.editing.as_ref().and_then(|e| e.error.clone());
        let (message, is_problem) = match (error, &self.notice) {
            (Some(error), _) => (error, true),
            (None, Some(Notice::Problem(text))) => (text.clone(), true),
            // New edits make "Sent" out of date.
            (None, Some(Notice::Info(text))) if !self.is_changed(cx) => (text.clone(), false),
            (None, _) => (
                format!(
                    "{} of {MAX_MIXES} mixes. Double-click a weight, offset or name to edit it.",
                    mixes.rows.len()
                ),
                false,
            ),
        };
        div()
            .text_sm()
            .text_color(if is_problem {
                cx.theme().danger
            } else {
                cx.theme().muted_foreground
            })
            .child(message)
    }
}

impl Render for MixesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("mixes")
            .key_context("Mixes")
            .on_action(cx.listener(|this, _: &EditCell, window, cx| {
                if this.sending.is_some() {
                    return;
                }
                this.table.update(cx, |table, cx| {
                    // Enter reaches this from inside the editor too, since the
                    // editor is part of the table.
                    let input = table.delegate().editing.as_ref().map(|e| e.input.clone());
                    if let Some(input) = input {
                        if Mixes::commit(table, &input, cx) {
                            Mixes::end_edit(table, window, cx);
                        }
                    } else if let Some((row, col)) = table.selected_cell() {
                        Mixes::begin_edit(table, row, col, window, cx);
                    }
                });
            }))
            .size_full()
            .gap_3()
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.table).stripe(true))
                    // Changes made while sending would be lost.
                    .when(self.sending.is_some(), |this| {
                        this.child(div().absolute().size_full().occlude())
                    }),
            )
            .child(self.render_message(cx))
    }
}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", EditCell, Some("Mixes > DataTable")),
        KeyBinding::new("f2", EditCell, Some("Mixes > DataTable")),
        KeyBinding::new("escape", CancelEdit, Some("MixCellEditor > Input")),
    ]);
}

#[cfg(test)]
mod tests {
    // Not a glob: GPUI's own `test` macro would shadow the built-in one.
    use super::{Edit, Field, Mixes, typed};
    use model::{Amount, MixChange, Model};

    #[test]
    fn rows_keep_their_identity() {
        let mut model = Model::parse("header:\n  name: Test\n");
        for channel in [1, 2, 4] {
            model.add_mix(channel, None);
        }
        let mut mixes = Mixes::new(model);
        assert_eq!(mixes.ids, [0, 1, 2]);
        assert_eq!(mixes.apply(0, Edit::Channel(3)), Some(1));
        assert_eq!(mixes.ids, [1, 0, 2]);
        assert_eq!(mixes.add(Some(0)), 1);
        assert_eq!(mixes.ids, [1, 3, 0, 2]);
        mixes.remove(0);
        assert_eq!(mixes.ids, [3, 0, 2]);
        let change = MixChange::Weight(Amount::Percent(7));
        assert_eq!(mixes.apply(0, Edit::Change(change)), Some(1));
        assert_eq!(mixes.text(1, Field::Weight), "7%");
        let channels: Vec<_> = mixes.rows.iter().map(|m| m.channel).collect();
        assert_eq!(channels, [2, 3, 4]);
    }

    #[test]
    fn long_names_are_refused() {
        for (name, fits) in [
            ("Rudder", true),
            ("Rudders", false),
            ("ééé", true),
            ("éééé", false),
        ] {
            assert_eq!(typed(Field::Name, name).is_ok(), fits, "{name}");
        }
    }
}
