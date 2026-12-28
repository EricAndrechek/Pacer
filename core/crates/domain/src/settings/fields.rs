//! A value, field by field, so that what is wrong can be said of the field it is in.

use serde_json::{Map, Value};

use crate::{Extras, Invalid};

/// No week comes near it, in dollars or in tokens. Up to here a number like this one is exact
/// to the last digit, and fits in every integer that somebody makes of it.
const TOO_MUCH: f64 = 1e15;

/// What is left of it once every field that has a name here was taken.
pub struct Fields(Map<String, Value>);

const fn wrong(field: &'static str, problem: &'static str) -> Invalid {
    Invalid { field, problem }
}

impl Fields {
    pub fn of(value: &Value) -> Result<Self, Invalid> {
        let fields = value.as_object().cloned();
        fields
            .map(Self)
            .ok_or(wrong("the value", "is not an object with fields"))
    }

    /// Absent and `null` both say nothing.
    fn take(&mut self, field: &'static str) -> Option<Value> {
        self.0.remove(field).filter(|value| !value.is_null())
    }

    /// What was switched off says so. Everything else is on.
    pub fn on(&mut self) -> Result<bool, Invalid> {
        Ok(self.flag("on")?.unwrap_or(true))
    }

    pub fn flag(&mut self, field: &'static str) -> Result<Option<bool>, Invalid> {
        let Some(value) = self.take(field) else {
            return Ok(None);
        };
        let flag = value.as_bool();
        flag.map(Some)
            .ok_or(wrong(field, "is neither true nor false"))
    }

    pub fn text(&mut self, field: &'static str) -> Result<Option<String>, Invalid> {
        match self.take(field) {
            None => Ok(None),
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(text)),
            Some(Value::String(_)) => Err(wrong(field, "is empty")),
            Some(_) => Err(wrong(field, "is not a text")),
        }
    }

    pub fn texts(&mut self, field: &'static str) -> Result<Vec<String>, Invalid> {
        let Some(value) = self.take(field) else {
            return Ok(vec![]);
        };
        let texts = value.as_array().and_then(|all| {
            let texts = all.iter().map(|one| one.as_str().map(str::to_owned));
            texts.collect::<Option<Vec<_>>>()
        });
        let texts = texts.ok_or(wrong(field, "is not a list of texts"))?;
        match texts.iter().any(|text| text.trim().is_empty()) {
            true => Err(wrong(field, "has an empty one in it")),
            false => Ok(texts),
        }
    }

    /// The same, where an empty list says something else than none at all.
    pub fn texts_if_said(&mut self, field: &'static str) -> Result<Option<Vec<String>>, Invalid> {
        match self.0.get(field).is_some_and(|value| !value.is_null()) {
            true => self.texts(field).map(Some),
            false => Ok(None),
        }
    }

    /// A list of values that have fields of their own, each to be read as one.
    pub fn objects(&mut self, field: &'static str) -> Result<Option<Vec<Self>>, Invalid> {
        let Some(value) = self.take(field) else {
            return Ok(None);
        };
        let all = value.as_array().and_then(|all| {
            let all = all.iter().map(|one| one.as_object().cloned().map(Self));
            all.collect::<Option<Vec<_>>>()
        });
        all.map(Some)
            .ok_or(wrong(field, "is not a list of values with fields"))
    }

    /// Whole paths: `~` means something to a shell only.
    pub fn folders(&mut self, field: &'static str) -> Result<Vec<String>, Invalid> {
        let folders = self.texts(field)?;
        match folders.iter().all(|folder| is_whole(folder)) {
            true => Ok(folders),
            false => Err(wrong(field, "has one that is not a whole path")),
        }
    }

    /// Whole paths, or from the home of whoever wrote them (`~/`), for a setting whose reader
    /// knows where that is.
    pub fn folders_or_of_home(&mut self, field: &'static str) -> Result<Vec<String>, Invalid> {
        let folders = self.texts(field)?;
        let is_of_home = |folder: &str| folder == "~" || folder.starts_with("~/");
        let mut all = folders.iter();
        match all.all(|folder| is_whole(folder) || is_of_home(folder)) {
            true => Ok(folders),
            false => Err(wrong(field, "has one that is not a whole path")),
        }
    }

    /// Of dollars or tokens: more than nothing, and not more than there can be. Whoever reads
    /// it may make a whole number of it.
    pub fn amount(&mut self, field: &'static str) -> Result<Option<f64>, Invalid> {
        let Some(value) = self.take(field) else {
            return Ok(None);
        };
        let amount = value.as_f64().ok_or(wrong(field, "is not a number"))?;
        match amount {
            _ if amount <= 0.0 => Err(wrong(field, "is not more than 0")),
            _ if amount < TOO_MUCH => Ok(Some(amount)),
            _ => Err(wrong(field, "is more than anybody can use")),
        }
    }

    pub fn whole(&mut self, field: &'static str) -> Result<Option<i64>, Invalid> {
        let Some(value) = self.take(field) else {
            return Ok(None);
        };
        let number = value.as_i64();
        number
            .map(Some)
            .ok_or(wrong(field, "is not a whole number"))
    }

    /// Sorted, each once.
    pub fn percentages(&mut self, field: &'static str) -> Result<Vec<u8>, Invalid> {
        let Some(value) = self.take(field) else {
            return Ok(vec![]);
        };
        let percentage = |one: &Value| {
            let one = one.as_u64().and_then(|one| u8::try_from(one).ok());
            one.filter(|one| (1..=100).contains(one))
        };
        let all = value.as_array().and_then(|all| {
            let all = all.iter().map(percentage);
            all.collect::<Option<std::collections::BTreeSet<_>>>()
        });
        all.map(|all| all.into_iter().collect())
            .ok_or(wrong(field, "is not a list of whole numbers from 1 to 100"))
    }

    pub fn color(&mut self, field: &'static str) -> Result<Option<String>, Invalid> {
        let color = self.text(field)?;
        let is_color = |text: &str| {
            let digits = text.strip_prefix('#');
            digits.is_some_and(|it| it.len() == 6 && it.bytes().all(|b| b.is_ascii_hexdigit()))
        };
        match color {
            Some(color) if !is_color(&color) => {
                Err(wrong(field, "is not a colour such as #2f80ed"))
            }
            color => Ok(color),
        }
    }

    /// What nobody here has a name for.
    pub fn others(self) -> Extras {
        self.0.into_iter().collect()
    }
}

/// From the root on: `/w/acme`, `C:\w\acme`.
pub fn is_whole(path: &str) -> bool {
    let mut letters = path.chars();
    let drive = letters.next().is_some_and(|it| it.is_ascii_alphabetic());
    path.starts_with('/') || path.starts_with("\\\\") || drive && letters.next() == Some(':')
}

/// For a field that has to be there.
pub fn there<T>(field: &'static str, value: Option<T>) -> Result<T, Invalid> {
    value.ok_or(wrong(field, "is missing"))
}
