//! The model file being edited, and how it goes back to the radio.

use std::path::PathBuf;

use model::{Model, SdCard};

/// A model as it was on the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub model: Model,
}

impl Saved {
    /// Reads the model that the radio has selected.
    pub fn read(card: &SdCard) -> Result<Self, model::Error> {
        let path = card.current_model()?;
        let model = SdCard::read_model(&path)?;
        Ok(Self { path, model })
    }
}

/// How sending went.
#[derive(Debug, PartialEq)]
pub enum Sent {
    Done {
        /// What is on the card now.
        saved: Saved,
        /// Whether the radio has this model selected.
        selected: bool,
    },
    /// The mixes also changed on the radio, so nothing was written.
    Conflict,
    Failed(String),
}

/// Writes the edited mixes to the card. The radio must be off. `overwrite`
/// ignores changes that the radio made to the mixes.
pub fn send(card: &SdCard, base: &Saved, edited: &Model, overwrite: bool) -> Sent {
    let write = || -> Result<Sent, model::Error> {
        // The radio may have saved other settings since we read the file.
        let mut model = SdCard::read_model(&base.path)?;
        if overwrite {
            model.take_mixes(edited);
        } else if model.merge_mixes(&base.model, edited).is_err() {
            return Ok(Sent::Conflict);
        }
        SdCard::write_model(&base.path, &model)?;
        Ok(Sent::Done {
            selected: card.current_model().is_ok_and(|path| path == base.path),
            saved: Saved {
                path: base.path.clone(),
                model,
            },
        })
    };
    write().unwrap_or_else(|error| Sent::Failed(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::{Amount, MixChange};

    fn sample(weight: i32) -> Model {
        let mut model = Model::parse("header:\n  name: Test\n");
        model.add_mix(1, None);
        model.change_mix(0, MixChange::Weight(Amount::Percent(weight)));
        model
    }

    #[test]
    fn asks_before_undoing_the_radios_changes() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["RADIO", "MODELS"] {
            std::fs::create_dir(folder.path().join(name)).unwrap();
        }
        let settings = folder.path().join("RADIO").join("radio.yml");
        std::fs::write(&settings, "currModelFilename: \"model1.yml\"\n").unwrap();
        let card = SdCard::new(folder.path());
        let path = card.current_model().unwrap();
        let read = || SdCard::read_model(&path).unwrap();
        let base = Saved {
            path: path.clone(),
            model: sample(100),
        };

        let (radio, edited) = (sample(10), sample(20));
        SdCard::write_model(&path, &radio).unwrap();
        assert_eq!(send(&card, &base, &edited, false), Sent::Conflict);
        assert_eq!(read(), radio);

        let Sent::Done { saved, selected } = send(&card, &base, &edited, true) else {
            panic!("not sent");
        };
        assert!(selected);
        assert_eq!((&saved.model, &read()), (&edited, &edited));

        std::fs::write(&settings, "currModelFilename: \"model2.yml\"\n").unwrap();
        let again = send(&card, &saved, &sample(30), false);
        assert!(matches!(
            again,
            Sent::Done {
                selected: false,
                ..
            }
        ));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            send(&card, &saved, &edited, true),
            Sent::Failed(_)
        ));
    }
}
