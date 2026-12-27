//! The files on a radio's SD card.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{Document, Model};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("could not write {path}: {source}")]
    Write { path: PathBuf, source: io::Error },
    #[error("the radio has no model selected")]
    NoModel,
}

/// A model on the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFile {
    /// Its file name, such as `model1.yml`.
    pub file: String,
    /// Its own name, or the file's if it has none or can't be read.
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct SdCard {
    root: PathBuf,
}

fn read(path: &Path) -> Result<String, Error> {
    // Text that is not UTF-8 is an error, as it could not be written back.
    fs::read_to_string(path).map_err(|source| Error::Read {
        path: path.into(),
        source,
    })
}

/// Writes a file. A failure part way leaves the old one as it was.
fn write(path: &Path, text: &str) -> Result<(), Error> {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    fs::write(&new, text)
        .and_then(|()| fs::rename(&new, path))
        .map_err(|source| {
            let _ = fs::remove_file(&new);
            Error::Write {
                path: path.into(),
                source,
            }
        })
}

/// Sorts `model2.yml` before `model10.yml`.
fn natural_order(file: &str) -> (String, u64, String) {
    let stem = file.strip_suffix(".yml").unwrap_or(file);
    let letters = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = stem[letters.len()..].parse().unwrap_or(0);
    (letters.to_lowercase(), number, file.into())
}

impl SdCard {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn settings_path(&self) -> PathBuf {
        self.root.join("RADIO").join("radio.yml")
    }

    pub fn model_path(&self, file: &str) -> PathBuf {
        self.root.join("MODELS").join(file)
    }

    /// One of the radio's settings, unless it is missing or empty.
    pub fn setting(&self, key: &str) -> Option<String> {
        let settings = Document::parse(&read(&self.settings_path()).ok()?);
        let value = settings.value(settings.find(None, key)?);
        Some(value).filter(|value| !value.is_empty())
    }

    /// Changes one of the radio's settings, given as it should be written. The
    /// radio must be off.
    pub fn change_setting(&self, key: &str, value: &str) -> Result<(), Error> {
        let path = self.settings_path();
        let mut settings = Document::parse(&read(&path)?);
        let at = settings
            .find(None, key)
            .unwrap_or_else(|| settings.insert_top(key, &[]));
        settings.set_value(at, value);
        // The radio refuses settings that don't match their checksum, but not
        // settings without one.
        if let Some(at) = settings.find(None, "checksum") {
            settings.remove_section(at);
        }
        write(&path, &settings.to_string())
    }

    /// The radio this card was used in, such as `tx16s`, if its settings say.
    pub fn board(&self) -> Option<String> {
        self.setting("board")
    }

    /// Every model on the card.
    pub fn models(&self) -> Result<Vec<ModelFile>, Error> {
        let folder = self.root.join("MODELS");
        let failed = |source| Error::Read {
            path: folder.clone(),
            source,
        };
        let mut models = Vec::new();
        for entry in fs::read_dir(&folder).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let Ok(file) = entry.file_name().into_string() else {
                continue;
            };
            // macOS leaves "._model1.yml" files on cards.
            if !file.ends_with(".yml") || file.starts_with('.') || file == "labels.yml" {
                continue;
            }
            let name = Self::read_model(&entry.path()).map_or_else(|_| String::new(), |m| m.name());
            models.push(ModelFile {
                name: if name.is_empty() { file.clone() } else { name },
                file,
            });
        }
        models.sort_by_cached_key(|model| natural_order(&model.file));
        Ok(models)
    }

    /// Makes the radio use another model. The radio must be off.
    pub fn select_model(&self, file: &str) -> Result<(), Error> {
        self.change_setting("currModelFilename", &crate::quote(file))
    }

    /// The file of the model the radio has selected.
    pub fn current_model(&self) -> Result<PathBuf, Error> {
        let settings = Document::parse(&read(&self.settings_path())?);
        let name = settings
            .find(None, "currModelFilename")
            .map(|at| settings.value(at))
            .unwrap_or_default();
        // Only a plain file name, so that a damaged file can't lead elsewhere.
        if name.is_empty() || Path::new(&name).file_name() != Some(name.as_ref()) {
            return Err(Error::NoModel);
        }
        Ok(self.model_path(&name))
    }

    pub fn read_model(path: &Path) -> Result<Model, Error> {
        Ok(Model::parse(&read(path)?))
    }

    /// Saves a model. A failure part way leaves the old file as it was.
    pub fn write_model(path: &Path, model: &Model) -> Result<(), Error> {
        write(path, &model.to_string())
    }
}
