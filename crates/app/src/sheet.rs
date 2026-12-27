//! The tables of inputs, mixes and outputs. One table shows one of them at a
//! time, and edits its own copy of the model.

use std::{collections::BTreeMap, rc::Rc};

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        table::{Column, TableDelegate, TableState},
    },
    prelude::*,
    *,
};
use model::{
    Amount, Curve, INPUT_LIMIT, INPUT_NAME_LENGTH, InputChange, InputLine, Limit, MAX_CHANNELS,
    MAX_CURVES, MAX_INPUT_LINES, MAX_INPUTS, MAX_MIXES, MIX_LIMIT, Mix, MixChange, Model,
    Multiplex, NAME_LENGTH, Output, OutputChange, Part, Side, Trim, label, parse_center,
};

use crate::editor::CancelEdit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Input,
    InputName,
    Channel,
    Multiplex,
    Source,
    Weight,
    Offset,
    Switch,
    Curve,
    CurveAmount,
    Side,
    Trim,
    Subtrim,
    Min,
    Max,
    Inverted,
    Center,
    Symmetrical,
    Name,
}

type Columns = &'static [(Field, &'static str, f32)];

const INPUT_COLUMNS: Columns = &[
    (Field::Input, "Input", 64.),
    (Field::InputName, "Input name", 92.),
    (Field::Source, "Source", 88.),
    (Field::Weight, "Weight", 72.),
    (Field::Offset, "Offset", 72.),
    (Field::Switch, "Switch", 80.),
    (Field::Curve, "Curve", 84.),
    (Field::CurveAmount, "Amount", 76.),
    (Field::Side, "Side", 72.),
    (Field::Trim, "Trim", 90.),
    (Field::Name, "Name", 84.),
];

const MIX_COLUMNS: Columns = &[
    (Field::Channel, "Channel", 84.),
    (Field::Multiplex, "Multiplex", 104.),
    (Field::Source, "Source", 100.),
    (Field::Weight, "Weight", 84.),
    (Field::Offset, "Offset", 84.),
    (Field::Switch, "Switch", 90.),
    (Field::Name, "Name", 104.),
];

const OUTPUT_COLUMNS: Columns = &[
    (Field::Channel, "Channel", 72.),
    (Field::Name, "Name", 84.),
    (Field::Subtrim, "Subtrim", 78.),
    (Field::Min, "Min", 82.),
    (Field::Max, "Max", 82.),
    (Field::Inverted, "Direction", 92.),
    (Field::Curve, "Curve", 90.),
    (Field::Center, "PPM center", 96.),
    (Field::Symmetrical, "Subtrim mode", 116.),
];

fn columns(part: Part) -> Columns {
    match part {
        Part::Inputs => INPUT_COLUMNS,
        Part::Mixes => MIX_COLUMNS,
        Part::Outputs => OUTPUT_COLUMNS,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Edit {
    Input(InputChange),
    InputNumber(u8),
    /// Names the input that the line belongs to.
    InputName(String),
    Mix(MixChange),
    Channel(u8),
    Output(OutputChange),
}

/// An entry in a cell's menu.
struct Choice {
    label: SharedString,
    edit: Edit,
}

fn choice(label: impl Into<SharedString>, edit: Edit) -> Choice {
    Choice {
        label: label.into(),
        edit,
    }
}

/// The rows of the part on show, read again after every change.
enum Rows {
    Inputs(Vec<InputLine>),
    Mixes(Vec<Mix>),
    Outputs(Vec<Output>),
}

impl Rows {
    fn read(model: &Model, part: Part) -> Self {
        match part {
            Part::Inputs => Self::Inputs(model.input_lines()),
            Part::Mixes => Self::Mixes(model.mixes()),
            Part::Outputs => Self::Outputs(model.outputs()),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Inputs(rows) => rows.len(),
            Self::Mixes(rows) => rows.len(),
            Self::Outputs(rows) => rows.len(),
        }
    }
}

/// The menus that are the same for every row but take long to make.
struct Menus {
    sources: Rc<[Choice]>,
    switches: Rc<[Choice]>,
}

impl Menus {
    fn new(model: &Model, part: Part, inputs: &[(u32, String)]) -> Self {
        let source = |name: String| {
            let label = label::source(&name, inputs);
            match part {
                Part::Inputs => choice(label, Edit::Input(InputChange::Source(name))),
                _ => choice(label, Edit::Mix(MixChange::Source(name))),
            }
        };
        let switch = |name: String| {
            let label = label::switch(&name);
            match part {
                Part::Inputs => choice(label, Edit::Input(InputChange::Switch(name))),
                _ => choice(label, Edit::Mix(MixChange::Switch(name))),
            }
        };
        let (sources, switches) = match part {
            Part::Inputs => (model.input_sources(), model.switches()),
            Part::Mixes => (model.sources(), model.switches()),
            Part::Outputs => Default::default(),
        };
        Self {
            sources: sources.into_iter().map(source).collect(),
            switches: switches.into_iter().map(switch).collect(),
        }
    }
}

struct Editing {
    id: u64,
    field: Field,
    input: Entity<InputState>,
    error: Option<String>,
    _events: Subscription,
}

pub struct Sheet {
    model: Model,
    part: Part,
    rows: Rows,
    /// Identifies each row while others come and go.
    ids: Vec<u64>,
    next_id: u64,
    inputs: Vec<(u32, String)>,
    curves: BTreeMap<i32, String>,
    menus: Menus,
    editing: Option<Editing>,
}

pub type Table = TableState<Sheet>;

impl Sheet {
    pub fn new(model: Model, part: Part) -> Self {
        let rows = Rows::read(&model, part);
        let inputs = model.inputs();
        let next_id = rows.len() as u64;
        Self {
            menus: Menus::new(&model, part, &inputs),
            curves: model.curve_names(),
            ids: (0..next_id).collect(),
            next_id,
            model,
            part,
            rows,
            inputs,
            editing: None,
        }
    }

    pub fn model(&self) -> &Model {
        &self.model
    }

    pub fn part(&self) -> Part {
        self.part
    }

    /// Shows another part of the same model.
    pub fn show(&mut self, part: Part) {
        *self = Self::new(self.model.clone(), part);
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many rows there can be, if that's up to the user.
    pub fn capacity(&self) -> Option<usize> {
        match self.part {
            Part::Inputs => Some(MAX_INPUT_LINES),
            Part::Mixes => Some(MAX_MIXES),
            Part::Outputs => None,
        }
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Why the text being typed is not valid.
    pub fn error(&self) -> Option<String> {
        self.editing.as_ref()?.error.clone()
    }

    pub fn stop_editing(&mut self) {
        self.editing = None;
    }

    fn refresh(&mut self) {
        self.rows = Rows::read(&self.model, self.part);
        let inputs = self.model.inputs();
        if inputs != self.inputs {
            self.menus = Menus::new(&self.model, self.part, &inputs);
            self.inputs = inputs;
        }
    }

    fn text(&self, row: usize, field: Field) -> String {
        let amount = |amount: &Amount| match amount {
            Amount::Percent(number) => format!("{number}%"),
            Amount::Source(_) => amount.text(),
        };
        let limit = |limit: &Limit| match limit {
            Limit::Tenths(_) => format!("{}%", limit.text()),
            Limit::Source(_) => limit.text(),
        };
        let source = |source: &str| label::source(source, &self.inputs);
        match (&self.rows, field) {
            (Rows::Inputs(rows), field) => {
                let line = &rows[row];
                match field {
                    Field::Input => format!("I{}", line.input),
                    Field::InputName => self.input_name(line.input),
                    Field::Source => source(&line.source),
                    Field::Weight => amount(&line.weight),
                    Field::Offset => amount(&line.offset),
                    Field::Switch => label::switch(&line.switch),
                    Field::Curve => self.curve_text(&line.curve),
                    Field::CurveAmount => line.curve.amount().map_or_else(String::new, amount),
                    Field::Side => line.side.label().into(),
                    Field::Trim => line.trim.label(&line.source),
                    Field::Name => line.name.clone(),
                    _ => String::new(),
                }
            }
            (Rows::Mixes(rows), field) => {
                let mix = &rows[row];
                match field {
                    Field::Channel => format!("CH{}", mix.channel),
                    Field::Multiplex => mix.multiplex.label().into(),
                    Field::Source => source(&mix.source),
                    Field::Weight => amount(&mix.weight),
                    Field::Offset => amount(&mix.offset),
                    Field::Switch => label::switch(&mix.switch),
                    Field::Name => mix.name.clone(),
                    _ => String::new(),
                }
            }
            (Rows::Outputs(rows), field) => {
                let output = &rows[row];
                match field {
                    Field::Channel => format!("CH{}", row + 1),
                    Field::Name => output.name.clone(),
                    Field::Subtrim => limit(&output.subtrim),
                    Field::Min => limit(&output.min),
                    Field::Max => limit(&output.max),
                    Field::Inverted => direction(output.inverted).into(),
                    Field::Curve => label::curve(output.curve, &self.curves),
                    Field::Center => format!("{} µs", output.center),
                    Field::Symmetrical => subtrim_mode(output.symmetrical).into(),
                    _ => String::new(),
                }
            }
        }
    }

    fn input_name(&self, input: u8) -> String {
        let number = u32::from(input) - 1;
        let input = self.inputs.iter().find(|(n, _)| *n == number);
        input.map_or_else(String::new, |(_, name)| name.clone())
    }

    fn curve_text(&self, curve: &Curve) -> String {
        match curve {
            Curve::Diff(_) => "Diff".into(),
            Curve::Expo(_) => "Expo".into(),
            Curve::Function(number) => usize::try_from(number - 1)
                .ok()
                .and_then(|index| Curve::FUNCTIONS.get(index))
                .map_or_else(|| "---".into(), |name| (*name).into()),
            Curve::Custom(number) => label::curve(*number, &self.curves),
        }
    }

    /// The entries of a cell's menu, for cells that have one.
    fn choices(&self, row: usize, field: Field) -> Option<Rc<[Choice]>> {
        let curves = || (1..=MAX_CURVES).chain((1..=MAX_CURVES).map(|n| -n));
        match (&self.rows, field) {
            (Rows::Inputs(_) | Rows::Mixes(_), Field::Source) => Some(self.menus.sources.clone()),
            (Rows::Inputs(_) | Rows::Mixes(_), Field::Switch) => Some(self.menus.switches.clone()),
            (Rows::Inputs(_), Field::Input) => Some(
                (1..=MAX_INPUTS)
                    .map(|n| choice(format!("I{n}"), Edit::InputNumber(n)))
                    .collect(),
            ),
            (Rows::Inputs(_), Field::Curve) => {
                let none = Amount::Percent(0);
                let functions = 1..=Curve::FUNCTIONS.len() as i32;
                Some(
                    [Curve::Expo(none.clone()), Curve::Diff(none)]
                        .into_iter()
                        .chain(functions.map(Curve::Function))
                        .chain(curves().map(Curve::Custom))
                        .map(|c| choice(self.curve_text(&c), Edit::Input(InputChange::Curve(c))))
                        .collect(),
                )
            }
            (Rows::Inputs(_), Field::Side) => Some(
                Side::ALL
                    .iter()
                    .map(|&s| choice(s.label(), Edit::Input(InputChange::Side(s))))
                    .collect(),
            ),
            (Rows::Inputs(rows), Field::Trim) => {
                let source = &rows[row].source;
                Some(
                    Trim::choices(source)
                        .into_iter()
                        .map(|t| choice(t.label(source), Edit::Input(InputChange::Trim(t))))
                        .collect(),
                )
            }
            (Rows::Mixes(_), Field::Channel) => Some(
                (1..=MAX_CHANNELS)
                    .map(|n| choice(format!("CH{n}"), Edit::Channel(n)))
                    .collect(),
            ),
            (Rows::Mixes(_), Field::Multiplex) => Some(
                Multiplex::ALL
                    .iter()
                    .map(|&m| choice(m.label(), Edit::Mix(MixChange::Multiplex(m))))
                    .collect(),
            ),
            (Rows::Outputs(_), Field::Inverted) => Some(
                [false, true]
                    .map(|on| choice(direction(on), Edit::Output(OutputChange::Inverted(on))))
                    .into(),
            ),
            (Rows::Outputs(_), Field::Symmetrical) => Some(
                [false, true]
                    .map(|on| {
                        let edit = Edit::Output(OutputChange::Symmetrical(on));
                        choice(subtrim_mode(on), edit)
                    })
                    .into(),
            ),
            (Rows::Outputs(_), Field::Curve) => Some(
                [0].into_iter()
                    .chain(curves())
                    .map(|n| {
                        let edit = Edit::Output(OutputChange::Curve(n));
                        choice(label::curve(n, &self.curves), edit)
                    })
                    .collect(),
            ),
            _ => None,
        }
    }

    /// The text to start editing with, for cells that are typed in.
    fn editable(&self, row: usize, field: Field) -> Option<String> {
        match (&self.rows, field) {
            (_, Field::Name) | (Rows::Inputs(_), Field::InputName) => Some(self.text(row, field)),
            (Rows::Inputs(rows), Field::Weight) => Some(rows[row].weight.text()),
            (Rows::Inputs(rows), Field::Offset) => Some(rows[row].offset.text()),
            (Rows::Inputs(rows), Field::CurveAmount) => rows[row].curve.amount().map(Amount::text),
            (Rows::Mixes(rows), Field::Weight) => Some(rows[row].weight.text()),
            (Rows::Mixes(rows), Field::Offset) => Some(rows[row].offset.text()),
            (Rows::Outputs(rows), Field::Subtrim) => Some(rows[row].subtrim.text()),
            (Rows::Outputs(rows), Field::Min) => Some(rows[row].min.text()),
            (Rows::Outputs(rows), Field::Max) => Some(rows[row].max.text()),
            (Rows::Outputs(rows), Field::Center) => Some(rows[row].center.to_string()),
            _ => None,
        }
    }

    /// Reads typed text, or says why it is not valid.
    fn typed(&self, row: usize, field: Field, text: &str) -> Result<Edit, String> {
        // The radio counts bytes, so accented letters take up more.
        let name = |length: usize| match text.trim() {
            name if name.len() > length => Err(format!("Use at most {length} characters")),
            name => Ok(name.to_owned()),
        };
        let limit = self.model.output_limit();
        match (&self.rows, field) {
            (Rows::Inputs(rows), field) => {
                let amount = || Amount::parse(text, INPUT_LIMIT);
                let change = match (field, &rows[row].curve) {
                    (Field::InputName, _) => return name(INPUT_NAME_LENGTH).map(Edit::InputName),
                    (Field::Weight, _) => InputChange::Weight(amount()?),
                    (Field::Offset, _) => InputChange::Offset(amount()?),
                    (Field::CurveAmount, Curve::Diff(_)) => {
                        InputChange::Curve(Curve::Diff(amount()?))
                    }
                    (Field::CurveAmount, _) => InputChange::Curve(Curve::Expo(amount()?)),
                    _ => InputChange::Name(name(NAME_LENGTH)?),
                };
                Ok(Edit::Input(change))
            }
            (Rows::Mixes(_), field) => {
                let amount = || Amount::parse(text, MIX_LIMIT);
                Ok(Edit::Mix(match field {
                    Field::Weight => MixChange::Weight(amount()?),
                    Field::Offset => MixChange::Offset(amount()?),
                    _ => MixChange::Name(name(NAME_LENGTH)?),
                }))
            }
            (Rows::Outputs(_), field) => Ok(Edit::Output(match field {
                Field::Subtrim => OutputChange::Subtrim(Limit::parse(text, -1000..=1000)?),
                Field::Min => OutputChange::Min(Limit::parse(text, -limit..=0)?),
                Field::Max => OutputChange::Max(Limit::parse(text, 0..=limit)?),
                Field::Center => OutputChange::Center(parse_center(text)?),
                _ => OutputChange::Name(name(NAME_LENGTH)?),
            })),
        }
    }

    /// Applies an edit. Returns its row, which a new channel or input changes.
    fn apply(&mut self, id: u64, edit: Edit) -> Option<usize> {
        let row = self.row(id)?;
        let to = match edit {
            Edit::Input(change) => {
                self.model.change_input(row, change);
                row
            }
            Edit::InputNumber(input) => self.model.set_input_number(row, input),
            Edit::InputName(name) => {
                if let Rows::Inputs(rows) = &self.rows {
                    self.model.set_input_name(rows[row].input, &name);
                }
                row
            }
            Edit::Mix(change) => {
                self.model.change_mix(row, change);
                row
            }
            Edit::Channel(channel) => self.model.set_mix_channel(row, channel),
            Edit::Output(change) => {
                self.model.change_output(row as u8 + 1, change);
                row
            }
        };
        self.ids.remove(row);
        self.ids.insert(to, id);
        self.refresh();
        Some(to)
    }

    fn row(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|&i| i == id)
    }

    /// Adds a line to the channel or input of the row `after`, or of the last
    /// row. Returns its row.
    pub fn add(&mut self, after: Option<usize>) -> Option<usize> {
        let near = after.or(self.len().checked_sub(1));
        let row = match &self.rows {
            Rows::Inputs(rows) => {
                let input = near.map_or(1, |row| rows[row].input);
                self.model.add_input(input, after)
            }
            Rows::Mixes(rows) => {
                let channel = near.map_or(1, |row| rows[row].channel);
                self.model.add_mix(channel, after)
            }
            Rows::Outputs(_) => return None,
        };
        self.ids.insert(row, self.next_id);
        self.next_id += 1;
        self.refresh();
        Some(row)
    }

    pub fn remove(&mut self, row: usize) {
        match self.part {
            Part::Inputs => self.model.remove_input(row),
            Part::Mixes => self.model.remove_mix(row),
            Part::Outputs => return,
        }
        self.ids.remove(row);
        self.refresh();
    }

    pub fn begin_edit(
        table: &mut Table,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<Table>,
    ) {
        let sheet = table.delegate();
        let (Some(&id), Some(&(field, ..))) = (sheet.ids.get(row), columns(sheet.part).get(col))
        else {
            return;
        };
        let Some(text) = sheet.editable(row, field) else {
            return;
        };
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
            id,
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

    /// Finishes the edit under way, or starts one in the selected cell.
    pub fn enter(table: &mut Table, window: &mut Window, cx: &mut Context<Table>) {
        let input = table.delegate().editing.as_ref().map(|e| e.input.clone());
        if let Some(input) = input {
            if Self::commit(table, &input, cx) {
                Self::end_edit(table, window, cx);
            }
        } else if let Some((row, col)) = table.selected_cell() {
            Self::begin_edit(table, row, col, window, cx);
        }
    }

    /// Keeps what was typed, if it is valid.
    fn commit(table: &mut Table, input: &Entity<InputState>, cx: &mut Context<Table>) -> bool {
        let text = input.read(cx).value();
        let sheet = table.delegate_mut();
        let Some(editing) = sheet.editing.as_ref().filter(|e| e.input == *input) else {
            return false;
        };
        let (id, field) = (editing.id, editing.field);
        let Some(row) = sheet.row(id) else {
            return false;
        };
        // Leaving a value alone always works, even one that can't be typed.
        let unchanged = sheet.editable(row, field).is_some_and(|old| old == *text);
        let error = if unchanged {
            None
        } else {
            sheet
                .typed(row, field, &text)
                .map(|edit| sheet.apply(id, edit))
                .err()
        };
        let valid = error.is_none();
        if let Some(editing) = &mut sheet.editing {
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

fn direction(inverted: bool) -> &'static str {
    if inverted { "Inverted" } else { "Normal" }
}

fn subtrim_mode(symmetrical: bool) -> &'static str {
    if symmetrical {
        "Symmetrical"
    } else {
        "Center only"
    }
}

impl TableDelegate for Sheet {
    fn columns_count(&self, _: &App) -> usize {
        columns(self.part).len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let (field, name, width) = columns(self.part)[col];
        let column = Column::new(name, name).width(px(width)).movable(false);
        match field {
            Field::Weight
            | Field::Offset
            | Field::CurveAmount
            | Field::Subtrim
            | Field::Min
            | Field::Max
            | Field::Center => column.text_right(),
            _ => column,
        }
    }

    fn render_tr(&mut self, row: usize, _: &mut Window, _: &mut Context<Table>) -> Stateful<Div> {
        match self.ids.get(row) {
            Some(&id) => div().id(("row", id)),
            None => div().id(("empty", row)),
        }
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        (row < self.rows.len()).then(|| self.text(row, columns(self.part)[col].0).into())
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<Table>,
    ) -> impl IntoElement {
        let id = self.ids[row];
        let (field, label, _) = columns(self.part)[col];

        if let Some(editing) = self
            .editing
            .as_ref()
            .filter(|e| e.id == id && e.field == field)
        {
            return div()
                .id("cell-editor")
                .key_context("CellEditor")
                .w_full()
                .on_action(cx.listener(|table, _: &CancelEdit, window, cx| {
                    Sheet::end_edit(table, window, cx);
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
        let Some(choices) = self.choices(row, field) else {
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
                            // Choosing "Expo" again would reset its amount.
                            if checked {
                                return;
                            }
                            let edit = choices[index].edit.clone();
                            let _ = table.update(cx, |table, cx| {
                                if let Some(row) = table.delegate_mut().apply(id, edit) {
                                    // The line may have moved with its number.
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

#[cfg(test)]
mod tests {
    // Not a glob: GPUI's own `test` macro would shadow the built-in one.
    use super::{Edit, Field, Sheet, columns};
    use model::{Amount, Curve, InputChange, Limit, MixChange, Model, OutputChange, Part};

    #[test]
    fn rows_keep_their_identity() {
        let mut model = Model::parse("header:\n  name: Test\n");
        for channel in [1, 2, 4] {
            model.add_mix(channel, None);
        }
        let mut sheet = Sheet::new(model, Part::Mixes);
        assert_eq!(sheet.ids, [0, 1, 2]);
        assert_eq!(sheet.apply(0, Edit::Channel(3)), Some(1));
        assert_eq!(sheet.ids, [1, 0, 2]);
        assert_eq!(sheet.add(Some(0)), Some(1));
        assert_eq!(sheet.ids, [1, 3, 0, 2]);
        sheet.remove(0);
        assert_eq!(sheet.ids, [3, 0, 2]);
        let change = MixChange::Weight(Amount::Percent(7));
        assert_eq!(sheet.apply(0, Edit::Mix(change)), Some(1));
        assert_eq!(sheet.text(1, Field::Weight), "7%");
        let channels: Vec<_> = sheet.model.mixes().iter().map(|m| m.channel).collect();
        assert_eq!(channels, [2, 3, 4]);
    }

    #[test]
    fn long_names_are_refused() {
        let mut model = Model::parse("");
        model.add_input(1, None);
        model.add_mix(1, None);
        for part in Part::ALL {
            let sheet = Sheet::new(model.clone(), part);
            for (name, fits) in [
                ("Rudder", true),
                ("Rudders", false),
                ("ééé", true),
                ("éééé", false),
            ] {
                assert_eq!(sheet.typed(0, Field::Name, name).is_ok(), fits, "{name}");
            }
        }
        let sheet = Sheet::new(model, Part::Inputs);
        assert!(sheet.typed(0, Field::InputName, "Thro").is_ok());
        assert!(sheet.typed(0, Field::InputName, "Throt").is_err());
    }

    /// Every cell has a menu or can be typed in, except the channel of an
    /// output. Its text is one of the choices, or reads back as itself.
    #[test]
    fn every_cell_can_be_edited() {
        let mut model = Model::parse("");
        model.add_input(1, None);
        model.add_mix(1, None);
        for part in Part::ALL {
            let sheet = Sheet::new(model.clone(), part);
            for &(field, name, _) in columns(part) {
                let text = sheet.text(0, field);
                if let Some(choices) = sheet.choices(0, field) {
                    let current = choices.iter().filter(|c| *c.label == *text);
                    assert_eq!(current.count(), 1, "{part:?} {name}");
                } else if let Some(text) = sheet.editable(0, field) {
                    let edit = sheet.typed(0, field, &text).unwrap();
                    let mut same = Sheet::new(model.clone(), part);
                    same.apply(0, edit);
                    assert!(same.model.same_parts(&model), "{part:?} {name}");
                } else {
                    assert_eq!((part, field), (Part::Outputs, Field::Channel));
                }
            }
        }
    }

    #[test]
    fn typed_values_go_where_they_belong() {
        let mut model = Model::parse("extendedLimits: 1\n");
        model.add_input(1, None);
        model.change_input(0, InputChange::Curve(Curve::Diff(Amount::Percent(5))));
        let sheet = Sheet::new(model.clone(), Part::Inputs);
        let diff = InputChange::Curve(Curve::Diff(Amount::Percent(-20)));
        assert_eq!(
            sheet.typed(0, Field::CurveAmount, "-20"),
            Ok(Edit::Input(diff))
        );
        assert!(sheet.typed(0, Field::Weight, "101").is_err());

        let sheet = Sheet::new(model, Part::Outputs);
        let min = OutputChange::Min(Limit::Tenths(-1500));
        assert_eq!(sheet.typed(0, Field::Min, "-150"), Ok(Edit::Output(min)));
        assert!(sheet.typed(0, Field::Min, "10").is_err());
        assert!(sheet.typed(0, Field::Subtrim, "101").is_err());
        let usual = Sheet::new(Model::parse(""), Part::Outputs);
        assert!(usual.typed(0, Field::Min, "-101").is_err());
    }
}
