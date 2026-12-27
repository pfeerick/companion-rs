//! A card that someone opened. The simulator uses a temporary copy, so the
//! card itself changes only when someone saves to it.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use model::{Model, SdCard};
use tempfile::TempDir;

/// The radio that the simulator runs, as its settings name it.
const BOARD: &str = "tx16s";
/// Settings of a new TX16S, for cards that have none it can use.
const DEFAULT_SETTINGS: &str = include_str!("../../model/tests/files/firmware-radio.yml");
/// What the simulator needs from a card, besides its settings. Sounds are left
/// out, as they are large and the simulator is silent.
const FOLDERS: [&str; 3] = ["MODELS", "SCRIPTS", "IMAGES"];
/// Files from before this version may name things differently.
const OLDEST_TO_SAVE: (u32, u32) = (2, 12);

pub struct OpenCard {
    folder: PathBuf,
    copy: TempDir,
    /// Which other radio the card is from, if it is not from a TX16S.
    other_radio: Option<String>,
    /// The models as they were last read from the card or saved to it.
    models: HashMap<String, Model>,
}

/// Why a model was not saved.
#[derive(Debug, PartialEq)]
pub enum NotSaved {
    /// The mixes on the card are no longer the ones we read.
    Changed,
    Failed(String),
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        // Hidden files are the computer's own, not the radio's.
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let (kind, to) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy_folder(&entry.path(), &to)?;
        } else if kind.is_file() {
            // Only the contents: a copied read-only file could not be changed.
            fs::write(to, fs::read(entry.path())?)?;
        }
    }
    Ok(())
}

impl OpenCard {
    /// Reads a card. This copies files, so it can take a while.
    pub fn open(folder: &Path) -> Result<Self, String> {
        if !folder.join("MODELS").is_dir() {
            return Err(format!(
                "There is no MODELS folder in {}. Choose the top folder of the card.",
                folder.display()
            ));
        }
        let failed = |error: io::Error| format!("The card could not be copied: {error}");
        let copy = TempDir::with_prefix("companion-rs-").map_err(failed)?;
        for name in FOLDERS {
            let from = folder.join(name);
            if from.is_dir() {
                copy_folder(&from, &copy.path().join(name)).map_err(failed)?;
            }
        }

        let original = SdCard::new(folder);
        let board = original.board();
        let settings = if board.as_deref() == Some(BOARD) {
            fs::read(folder.join("RADIO").join("radio.yml")).map_err(failed)?
        } else {
            DEFAULT_SETTINGS.into()
        };
        fs::create_dir_all(copy.path().join("RADIO")).map_err(failed)?;
        fs::write(copy.path().join("RADIO").join("radio.yml"), settings).map_err(failed)?;

        let card = SdCard::new(copy.path());
        // Another radio's owner still expects the throttle on the same stick.
        if let Some(mode @ ("0" | "1" | "2" | "3")) = original.setting("stickMode").as_deref() {
            card.change_setting("stickMode", mode)
                .map_err(|e| e.to_string())?;
        }
        let files = card.models().map_err(|e| e.to_string())?;
        let first = files.first().ok_or("There are no models on this card.")?;
        // The model selected on the card, if it is there.
        let selected = original
            .current_model()
            .ok()
            .and_then(|path| Some(path.file_name()?.to_str()?.to_owned()))
            .filter(|selected| files.iter().any(|model| model.file == *selected))
            .unwrap_or_else(|| first.file.clone());
        card.select_model(&selected).map_err(|e| e.to_string())?;

        let models = files
            .into_iter()
            .filter_map(|model| {
                let text = SdCard::read_model(&card.model_path(&model.file)).ok()?;
                Some((model.file, text))
            })
            .collect();
        Ok(Self {
            folder: folder.into(),
            other_radio: match board {
                Some(board) if board == BOARD => None,
                Some(board) => Some(board),
                None => Some("an unknown radio".into()),
            },
            copy,
            models,
        })
    }

    /// The copy that the simulator uses.
    pub fn copy(&self) -> &Path {
        self.copy.path()
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The model as it is on the card.
    pub fn model(&self, file: &str) -> Option<&Model> {
        self.models.get(file)
    }

    /// Why a model can't be saved to this card, if it can't.
    pub fn read_only(&self, file: &str) -> Option<String> {
        if let Some(radio) = &self.other_radio {
            return Some(format!(
                "This card is from {radio}, not a TX16S, so you can try its models but not save them."
            ));
        }
        let (major, minor) = OLDEST_TO_SAVE;
        match self.model(file)?.version() {
            Some(version) if version >= OLDEST_TO_SAVE => None,
            _ => Some(format!(
                "This model was saved by EdgeTX before {major}.{minor}, so you can try it but not save it."
            )),
        }
    }

    /// Whether a version of a model has mixes that are not on the card.
    pub fn differs(&self, file: &str, model: &Model) -> bool {
        self.read_only(file).is_none()
            && self
                .model(file)
                .is_some_and(|saved| !saved.same_mixes(model))
    }

    /// Whether any model in the copy has mixes that are not on the card.
    pub fn is_unsaved(&self) -> bool {
        let card = SdCard::new(self.copy());
        self.models.keys().any(|file| {
            SdCard::read_model(&card.model_path(file)).is_ok_and(|model| self.differs(file, &model))
        })
    }

    /// Remembers what [`save`] put on the card.
    pub fn saved(&mut self, file: String, model: Model) {
        self.models.insert(file, model);
    }
}

/// Saves the mixes of `edited` to a card, and keeps a copy of the old file.
/// `base` is the model as we last knew it. Returns what is on the card now.
pub fn save(
    folder: &Path,
    file: &str,
    base: &Model,
    edited: &Model,
    overwrite: bool,
) -> Result<Model, NotSaved> {
    let failed = |error: model::Error| NotSaved::Failed(error.to_string());
    let path = SdCard::new(folder).model_path(file);
    let mut model = SdCard::read_model(&path).map_err(failed)?;
    if !overwrite && !model.same_mixes(base) {
        return Err(NotSaved::Changed);
    }
    back_up(folder, file, &model)
        .map_err(|e| NotSaved::Failed(format!("the old file could not be backed up: {e}")))?;
    model.update_mixes(edited);
    SdCard::write_model(&path, &model).map_err(failed)?;
    Ok(model)
}

/// Keeps every old version, as `model1.yml`, `model1-2.yml` and so on.
fn back_up(folder: &Path, file: &str, model: &Model) -> io::Result<()> {
    let backups = folder.join("BACKUP").join("companion-rs");
    fs::create_dir_all(&backups)?;
    let stem = file.strip_suffix(".yml").unwrap_or(file);
    let names = (2..).map(|n| format!("{stem}-{n}.yml"));
    for name in [file.to_owned()].into_iter().chain(names) {
        match fs::File::create_new(backups.join(name)) {
            Ok(mut backup) => {
                return io::Write::write_all(&mut backup, model.to_string().as_bytes());
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    unreachable!("the names never run out")
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::{Amount, MixChange};

    const MODEL: &str = "semver: 2.12.0\r\nheader: \r\n   name: \"Test\"\r\nmixData: \r\n -\r\n   destCh: 0\r\n   srcRaw: \"I0\"\r\n   weight: 100\r\n";

    fn card(settings: &str, models: &[(&str, &str)]) -> TempDir {
        let folder = tempfile::tempdir().unwrap();
        for name in ["RADIO", "MODELS"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        fs::write(folder.path().join("RADIO/radio.yml"), settings).unwrap();
        for (name, text) in models {
            fs::write(folder.path().join("MODELS").join(name), text).unwrap();
        }
        folder
    }

    fn with_weight(model: &Model, weight: i32) -> Model {
        let mut model = model.clone();
        model.change_mix(0, MixChange::Weight(Amount::Percent(weight)));
        model
    }

    #[test]
    fn saves_to_the_card_with_a_backup() {
        let settings = "checksum: 1\r\nboard: tx16s\r\ncurrModelFilename: \"model2.yml\"\r\n";
        let folder = card(settings, &[("model1.yml", MODEL), ("model2.yml", MODEL)]);
        let file = "model2.yml";
        let on_card = |name: &str| fs::read_to_string(folder.path().join(name)).unwrap();
        let mut open = OpenCard::open(folder.path()).unwrap();
        assert_eq!(open.read_only(file), None);
        assert!(!open.is_unsaved());

        // What happens to the copy does not reach the card.
        let copy = SdCard::new(open.copy());
        let path = copy.current_model().unwrap();
        assert!(path.ends_with(file));
        let base = open.model(file).unwrap().clone();
        let edited = with_weight(&base, 50);
        SdCard::write_model(&path, &edited).unwrap();
        assert!(open.is_unsaved() && open.differs(file, &edited));
        assert_eq!(on_card("MODELS/model2.yml"), MODEL);
        assert_eq!(on_card("RADIO/radio.yml"), settings);

        let saved = save(folder.path(), file, &base, &edited, false).unwrap();
        open.saved(file.into(), saved.clone());
        assert!(!open.is_unsaved());
        let new = MODEL.replace("weight: 100", "weight: 50");
        assert_eq!(on_card("MODELS/model2.yml"), new);
        assert_eq!(on_card("BACKUP/companion-rs/model2.yml"), MODEL);

        // Someone else changed the card.
        let theirs = MODEL.replace("weight: 100", "weight: 7");
        fs::write(folder.path().join("MODELS/model2.yml"), &theirs).unwrap();
        let edited = with_weight(&saved, 60);
        let save = |overwrite| save(folder.path(), file, &saved, &edited, overwrite);
        assert_eq!(save(false), Err(NotSaved::Changed));
        assert_eq!(on_card("MODELS/model2.yml"), theirs);
        assert!(save(true).unwrap().same_mixes(&edited));
        assert_eq!(on_card("BACKUP/companion-rs/model2-2.yml"), theirs);
        assert_eq!(on_card("MODELS/model1.yml"), MODEL);
    }

    #[test]
    fn some_cards_are_only_for_trying() {
        let old = MODEL.replace("2.12.0", "2.10.4");
        let models = [("model1.yml", MODEL), ("model2.yml", &*old)];
        let mine = card("board: tx16s\n", &models);
        let open = OpenCard::open(mine.path()).unwrap();
        assert_eq!(open.read_only("model1.yml"), None);
        assert!(open.read_only("model2.yml").is_some());

        for settings in [
            "board: t15\nstickMode: 3\ncurrModelFilename: model2.yml\n",
            "",
        ] {
            let other = card(settings, &models);
            let open = OpenCard::open(other.path()).unwrap();
            assert!(open.read_only("model1.yml").is_some());
            // The simulator gets settings that suit it.
            let copy = SdCard::new(open.copy());
            assert_eq!(copy.board().as_deref(), Some(BOARD));
            let mode = if settings.is_empty() { "0" } else { "3" };
            assert_eq!(copy.setting("stickMode").as_deref(), Some(mode));
            let selected = copy.current_model().unwrap();
            assert_eq!(selected.ends_with("model2.yml"), !settings.is_empty());
        }

        let empty = card("board: tx16s\n", &[]);
        assert!(OpenCard::open(empty.path()).is_err());
        assert!(OpenCard::open(&empty.path().join("RADIO")).is_err());
    }
}
