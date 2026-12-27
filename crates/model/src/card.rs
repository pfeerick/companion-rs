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

impl SdCard {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The file of the model the radio has selected.
    pub fn current_model(&self) -> Result<PathBuf, Error> {
        let settings = Document::parse(&read(&self.root.join("RADIO").join("radio.yml"))?);
        let name = settings
            .find(None, "currModelFilename")
            .map(|at| settings.value(at))
            .unwrap_or_default();
        // Only a plain file name, so that a damaged file can't lead elsewhere.
        if name.is_empty() || Path::new(&name).file_name() != Some(name.as_ref()) {
            return Err(Error::NoModel);
        }
        Ok(self.root.join("MODELS").join(name))
    }

    pub fn read_model(path: &Path) -> Result<Model, Error> {
        Ok(Model::parse(&read(path)?))
    }

    /// Saves a model. A failure part way leaves the old file as it was.
    pub fn write_model(path: &Path, model: &Model) -> Result<(), Error> {
        let mut new = path.as_os_str().to_owned();
        new.push(".new");
        let new = PathBuf::from(new);
        fs::write(&new, model.to_string())
            .and_then(|()| fs::rename(&new, path))
            .map_err(|source| {
                let _ = fs::remove_file(&new);
                Error::Write {
                    path: path.into(),
                    source,
                }
            })
    }
}
