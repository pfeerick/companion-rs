//! The model editor. It shows a table of the inputs, mixes or outputs of the
//! model selected on the simulated radio, and sends changes back to it, or saves
//! them to a card that was opened.

use std::{path::PathBuf, rc::Rc, time::Duration};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        tab::TabBar,
        table::{DataTable, TableEvent, TableState},
        v_flex,
    },
    prelude::*,
    *,
};
use model::{Model, ModelFile, Part, SdCard};

use crate::{
    card::{self, NotSaved, OpenCard},
    radio::{RadioView, sd_card},
    session::{self, Saved, Sent},
    sheet::{Sheet, Table},
};

actions!(editor, [EditCell, CancelEdit]);

/// How often to look for changes made on the radio.
const WATCH_INTERVAL: Duration = Duration::from_millis(500);

enum Notice {
    /// Shown until the model in the table changes from this.
    Info(String, Model),
    Problem(String),
}

/// What "Save to card" can do.
enum CanSave {
    Yes,
    NoChanges,
    /// The reason it never can.
    No(String),
}

pub struct Editor {
    table: Entity<Table>,
    radio: Entity<RadioView>,
    card: Option<SdCard>,
    /// The card that `card` is a copy of, if someone opened one.
    open: Option<OpenCard>,
    /// Every model on the card.
    models: Rc<[ModelFile]>,
    /// The model as it was read from the card. The table has the edited one.
    saved: Option<Saved>,
    /// What the last look at the card found, if it was new.
    found: Option<Saved>,
    notice: Option<Notice>,
    /// The radio changed the same table, so sending would undo that.
    conflict: bool,
    /// The model also changed on the opened card, so saving would undo that.
    card_conflict: bool,
    /// Sending, saving, or changing to another model or card.
    busy: Option<Task<()>>,
    _listing: Option<Task<()>>,
    _watch: Task<()>,
    _events: [Subscription; 3],
}

impl Editor {
    pub fn new(radio: Entity<RadioView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let table = cx.new(|cx| {
            TableState::new(Sheet::new(Model::parse(""), Part::Mixes), window, cx)
                .cell_selectable(true)
                .col_movable(false)
                .sortable(false)
        });
        let events = [
            cx.subscribe_in(&table, window, |_, table, event, window, cx| {
                if let TableEvent::DoubleClickedCell(row, col) = *event {
                    table.update(cx, |table, cx| {
                        Sheet::begin_edit(table, row, col, window, cx)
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
            open: None,
            models: Rc::new([]),
            saved: None,
            found: None,
            notice: None,
            conflict: false,
            card_conflict: false,
            busy: None,
            _listing: None,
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
        if self.busy.is_some() || self.table.read(cx).delegate().is_editing() {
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
            self.inform(
                "The radio has another model selected. Send or discard your changes to see it.",
                cx,
            );
        } else {
            let edited = self.table.read(cx).delegate().model();
            if (found.model.clone())
                .merge(&saved.model, edited, false)
                .is_err()
            {
                self.warn_of_conflict(cx);
            }
        }
    }

    fn warn_of_conflict(&mut self, cx: &mut Context<Self>) {
        self.conflict = true;
        self.notice = Some(Notice::Problem(
            "The radio changed the same table. Discard your changes, or overwrite the radio's."
                .into(),
        ));
        cx.notify();
    }

    fn inform(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let model = self.table.read(cx).delegate().model().clone();
        self.notice = Some(Notice::Info(text.into(), model));
        cx.notify();
    }

    fn problem(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.notice = Some(Notice::Problem(text.into()));
        cx.notify();
    }

    fn is_changed(&self, cx: &App) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.model != *self.table.read(cx).delegate().model())
    }

    /// Shows a model, dropping any changes.
    fn load(&mut self, saved: Saved, cx: &mut Context<Self>) {
        self.notice = None;
        self.conflict = false;
        self.card_conflict = false;
        let model = saved.model.clone();
        self.change(cx, |table, cx| {
            let part = table.delegate().part();
            *table.delegate_mut() = Sheet::new(model, part);
            table.clear_selection(cx);
        });
        self.saved = Some(saved);
        self.list_models(cx);
    }

    /// Reads the names of the card's models again.
    fn list_models(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.card.clone() else {
            return;
        };
        self._listing = Some(cx.spawn(async move |this, cx| {
            let models = cx
                .background_executor()
                .spawn(async move { card.models().unwrap_or_default() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.models = models.into();
                cx.notify();
            });
        }));
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.saved.take() {
            self.load(saved, cx);
        }
    }

    /// Does `work` while the radio is off, in the background. A running radio
    /// would not read its files again, and might write over them. `done` runs
    /// just before the radio starts again.
    fn while_off<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let stopped = self.radio.update(cx, |radio, cx| radio.stop(cx));
        self.notice = None;
        self.busy = Some(cx.spawn_in(window, async move |this, cx| {
            stopped.await;
            let result = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                done(this, result, cx);
                this.radio.update(cx, |radio, cx| radio.start(window, cx));
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Restarts the radio with the edited model.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(card), Some(saved)) = (self.card.clone(), self.saved.clone()) else {
            return;
        };
        let edited = self.table.read(cx).delegate().model().clone();
        let overwrite = self.conflict;
        self.while_off(
            window,
            cx,
            move || session::send(&card, &saved, &edited, overwrite),
            |this, sent, cx| match sent {
                Sent::Done { saved, selected } => {
                    this.load(saved, cx);
                    this.inform(
                        if selected {
                            "Sent. The radio restarted with your changes."
                        } else {
                            "Saved, but the radio has another model selected."
                        },
                        cx,
                    );
                }
                Sent::Conflict => this.warn_of_conflict(cx),
                Sent::Failed(error) => this.problem(format!("Not sent: {error}"), cx),
            },
        );
    }

    /// Restarts the radio with another model.
    fn choose_model(&mut self, file: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.card.clone() else {
            return;
        };
        if self.is_locked(cx) || self.file().as_ref() == Some(&file) {
            return;
        }
        if self.is_changed(cx) {
            let text = "Send or discard your changes before choosing another model.";
            return self.inform(text, cx);
        }
        self.while_off(
            window,
            cx,
            move || {
                card.select_model(&file)?;
                Saved::read(&card)
            },
            |this, read, cx| match read {
                Ok(saved) => this.load(saved, cx),
                Err(error) => this.problem(format!("The model can't be opened: {error}"), cx),
            },
        );
    }

    /// Asks before losing changes that are not on the opened card. The answer
    /// is `None` if there is nothing to ask.
    fn ask_to_lose(
        &self,
        question: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl Future<Output = bool> + use<>> {
        let unsaved = self
            .open
            .as_ref()
            .is_some_and(|open| self.differs_from_card(cx) || open.is_unsaved());
        if !unsaved {
            return None;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            question,
            Some("Unsaved changes will be lost."),
            &["Lose changes", "Cancel"],
            cx,
        );
        Some(async move { answer.await == Ok(0) })
    }

    /// Whether the window can close now. If not, this asks first.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Let a save finish. Nothing else would be lost.
        if self.busy.is_some() {
            return false;
        }
        let Some(answer) = self.ask_to_lose("Close without saving?", window, cx) else {
            return true;
        };
        cx.spawn_in(window, async move |_, cx| {
            if answer.await {
                let _ = cx.update(|window, _| window.remove_window());
            }
        })
        .detach();
        false
    }

    /// Lets someone choose a card's folder, and runs the radio on a copy of it.
    fn choose_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = self.ask_to_lose("Open another card without saving?", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(answer) = answer
                && !answer.await
            {
                return;
            }
            let chosen = cx.update(|_, cx| {
                cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Open card".into()),
                })
            });
            let Ok(chosen) = chosen else { return };
            let folder = match chosen.await {
                Ok(Ok(Some(folders))) => folders.into_iter().next(),
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.problem(format!("The folder can't be chosen: {error}"), cx);
                    });
                    None
                }
                _ => None,
            };
            if let Some(folder) = folder {
                let _ = this.update_in(cx, |this, window, cx| this.open_card(folder, window, cx));
            }
        })
        .detach();
    }

    /// Opens a card once the radio has finished starting.
    pub fn open_when_ready(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            while matches!(this.read_with(cx, |this, cx| this.is_locked(cx)), Ok(true)) {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
            let _ = this.update_in(cx, |this, window, cx| this.open_card(folder, window, cx));
        })
        .detach();
    }

    fn open_card(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_locked(cx) {
            return;
        }
        // The radio keeps running until the card has been read.
        self.busy = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .background_executor()
                .spawn(async move { OpenCard::open(&folder) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match opened {
                    Ok(open) => this.insert_card(open, window, cx),
                    Err(error) => this.problem(error, cx),
                }
            });
        }));
        self.notice = None;
        cx.notify();
    }

    fn insert_card(&mut self, open: OpenCard, window: &mut Window, cx: &mut Context<Self>) {
        let card = SdCard::new(open.copy());
        let read = card.clone();
        self.while_off(
            window,
            cx,
            move || Saved::read(&read),
            move |this, read, cx| {
                this.radio
                    .update(cx, |radio, _| radio.set_card(open.copy().into()));
                this._watch = Self::watch(Some(card.clone()), cx);
                this.card = Some(card);
                // The radio is off, so the old copy can go.
                this.open = Some(open);
                match read {
                    Ok(saved) => this.load(saved, cx),
                    Err(error) => this.problem(format!("The model can't be opened: {error}"), cx),
                }
            },
        );
    }

    /// The file name of the model in the table.
    fn file(&self) -> Option<String> {
        let name = self.saved.as_ref()?.path.file_name()?;
        Some(name.to_string_lossy().into_owned())
    }

    fn differs_from_card(&self, cx: &App) -> bool {
        let model = self.table.read(cx).delegate().model();
        matches!((&self.open, self.file()), (Some(open), Some(file)) if open.differs(&file, model))
    }

    fn can_save(&self, cx: &App) -> CanSave {
        let (Some(open), Some(file)) = (&self.open, self.file()) else {
            return CanSave::NoChanges;
        };
        match open.read_only(&file) {
            Some(reason) => CanSave::No(reason),
            None if self.differs_from_card(cx) => CanSave::Yes,
            None => CanSave::NoChanges,
        }
    }

    /// Saves the edited model to the opened card, sent or not.
    fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(open), Some(file)) = (&self.open, self.file()) else {
            return;
        };
        let Some(base) = open.model(&file).cloned() else {
            return;
        };
        let edited = self.table.read(cx).delegate().model().clone();
        let (folder, name) = (open.folder().to_owned(), file.clone());
        let overwrite = self.card_conflict;
        self.notice = None;
        self.busy = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { card::save(&folder, &name, &base, &edited, overwrite) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.card_conflict = result == Err(NotSaved::Changed);
                match result {
                    Ok(model) => {
                        if let Some(open) = &mut this.open {
                            open.saved(file, model);
                        }
                        this.inform(
                            "Saved to the card. The old file is in BACKUP/companion-rs.",
                            cx,
                        );
                    }
                    Err(NotSaved::Changed) => this.problem(
                        "This model has changed on the card since you opened it. \
                         Open the card again to see it, or overwrite the changes.",
                        cx,
                    ),
                    Err(NotSaved::Failed(error)) => {
                        this.problem(format!("Not saved: {error}"), cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    /// Whether the model and the card have to be left alone for now.
    fn is_locked(&self, cx: &App) -> bool {
        self.busy.is_some() || self.radio.read(cx).is_busy()
    }

    fn selected(&self, cx: &App) -> Option<usize> {
        let table = self.table.read(cx);
        table
            .selected_cell()
            .map(|(row, _)| row)
            .or_else(|| table.selected_row())
            .filter(|&row| row < table.delegate().len())
    }

    fn change(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Table, &mut Context<Table>)) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().stop_editing();
            change(table, cx);
            table.refresh(cx);
            cx.notify();
        });
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected(cx);
        self.change(cx, |table, cx| {
            if let Some(row) = table.delegate_mut().add(selected) {
                table.set_selected_cell(row, 0, cx);
            }
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected(cx) else { return };
        self.change(cx, |table, cx| {
            table.delegate_mut().remove(row);
            match table.delegate().len() {
                0 => table.clear_selection(cx),
                len => table.set_selected_cell(row.min(len - 1), 0, cx),
            }
        });
    }

    /// What still has to happen to the edited model.
    fn subtitle(&self, cx: &App) -> &'static str {
        match (&self.saved, self.is_changed(cx), self.differs_from_card(cx)) {
            (None, ..) if self.card.is_none() => "The simulated SD card can't be opened",
            (None, ..) => "Waiting for the radio…",
            (_, true, true) => "Not sent or saved",
            (_, true, false) => "Not sent",
            (_, false, true) => "Not saved to card",
            (_, false, false) => "",
        }
    }

    /// The card's folder and model, and the ways to change them.
    fn render_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.is_locked(cx);
        let file = self.file();
        let folder = match &self.open {
            Some(open) => open.folder().display().to_string(),
            None => "Practice card".into(),
        };
        let name = |model: &ModelFile| format!("{} ({})", model.name, model.file);
        let current = self
            .models
            .iter()
            .find(|model| Some(&model.file) == file.as_ref())
            .map_or_else(|| "Model".into(), name);
        let (models, this) = (self.models.clone(), cx.entity().downgrade());
        h_flex()
            .gap_2()
            .child(
                Button::new("open-card")
                    .small()
                    .label("Open card…")
                    .disabled(locked)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_card(window, cx))),
            )
            .child(
                Button::new("model")
                    .small()
                    .outline()
                    .label(current)
                    .dropdown_caret(true)
                    .disabled(locked || models.is_empty())
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu.scrollable(true).max_h(px(420.));
                        models.iter().fold(menu, |menu, model| {
                            let (this, chosen) = (this.clone(), model.file.clone());
                            menu.item(
                                PopupMenuItem::new(name(model))
                                    .checked(Some(&model.file) == file.as_ref())
                                    .on_click(move |_, window, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            this.choose_model(chosen.clone(), window, cx)
                                        });
                                    }),
                            )
                        })
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(folder),
            )
            .when(self.open.is_some(), |this| {
                this.child(
                    Button::new("save")
                        .small()
                        .label(if self.card_conflict {
                            "Overwrite card"
                        } else {
                            "Save to card"
                        })
                        .disabled(self.busy.is_some() || !matches!(self.can_save(cx), CanSave::Yes))
                        .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                )
            })
    }

    fn show(&mut self, part: Part, cx: &mut Context<Self>) {
        self.change(cx, |table, cx| {
            table.delegate_mut().show(part);
            table.clear_selection(cx);
            table.scroll_to_row(0, cx);
            table.scroll_to_col(0, cx);
        });
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let changed = self.is_changed(cx);
        let locked = self.saved.is_none() || self.busy.is_some();
        let sheet = self.table.read(cx).delegate();
        let (count, capacity) = (sheet.len(), sheet.capacity());
        let shown = Part::ALL.iter().position(|&part| part == sheet.part());
        h_flex()
            .gap_2()
            .child(
                TabBar::new("parts")
                    .segmented()
                    .small()
                    .selected_index(shown.unwrap_or(0))
                    .children(Part::ALL.map(title))
                    .on_click(cx.listener(|this, &index: &usize, _, cx| {
                        // Changes made while sending would be lost.
                        if this.busy.is_none() {
                            this.show(Part::ALL[index], cx);
                        }
                    })),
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
            .when_some(capacity, |this, capacity| {
                this.child(
                    Button::new("add-line")
                        .small()
                        .label("Add")
                        .disabled(locked || count >= capacity)
                        .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                )
                .child(
                    Button::new("delete-line")
                        .small()
                        .label("Delete")
                        .disabled(locked || self.selected(cx).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                )
            })
            .child(
                Button::new("discard")
                    .small()
                    .label("Discard")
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
        let sheet = self.table.read(cx).delegate();
        let (message, is_problem) = match (sheet.error(), &self.notice) {
            (Some(error), _) => (error, true),
            (None, Some(Notice::Problem(text))) => (text.clone(), true),
            // New edits make "Sent" out of date.
            (None, Some(Notice::Info(text, model))) if model == sheet.model() => {
                (text.clone(), false)
            }
            (None, _) => {
                let count = match (sheet.part(), sheet.capacity()) {
                    (Part::Inputs, Some(max)) => format!("{} of {max} input lines. ", sheet.len()),
                    (_, Some(max)) => format!("{} of {max} mixes. ", sheet.len()),
                    (_, None) => String::new(),
                };
                let help = format!("{count}Double-click a number or name to edit it.");
                match self.can_save(cx) {
                    CanSave::No(reason) => (format!("{help} {reason}"), false),
                    _ => (help, false),
                }
            }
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

fn title(part: Part) -> &'static str {
    match part {
        Part::Inputs => "Inputs",
        Part::Mixes => "Mixes",
        Part::Outputs => "Outputs",
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("editor")
            .key_context("Editor")
            .on_action(cx.listener(|this, _: &EditCell, window, cx| {
                if this.busy.is_some() {
                    return;
                }
                // Enter reaches this from inside a cell's editor too, since that
                // is part of the table.
                this.table
                    .update(cx, |table, cx| Sheet::enter(table, window, cx));
            }))
            .size_full()
            .gap_3()
            .child(self.render_card(cx))
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.table).stripe(true))
                    // Changes made while sending would be lost.
                    .when(self.busy.is_some(), |this| {
                        this.child(div().absolute().size_full().occlude())
                    }),
            )
            .child(self.render_message(cx))
    }
}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", EditCell, Some("Editor > DataTable")),
        KeyBinding::new("f2", EditCell, Some("Editor > DataTable")),
        KeyBinding::new("escape", CancelEdit, Some("CellEditor > Input")),
    ]);
}
