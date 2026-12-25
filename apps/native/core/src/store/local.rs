use std::{io, path::PathBuf, sync::Mutex};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use super::files::JsonFile;

/// How this machine's window is arranged: values by name, as the web keeps them in local storage.
pub struct Local {
    file: JsonFile,
    /// What the file held when it was first read, and what was set here since.
    values: Mutex<Option<Map<String, Value>>>,
}

impl Local {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { file: JsonFile::new(path), values: Mutex::default() }
    }

    /// The default when nothing was kept, or something this version cannot read.
    pub fn get<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        let mut values = self.values.lock().unwrap();
        let values = values.get_or_insert_with(|| self.file.read().map(|read| read.value).unwrap_or_default());
        values.get(name).and_then(|value| serde_json::from_value(value.clone()).ok()).unwrap_or_default()
    }

    /// Changes the value here at once. Call [`Local::save`] to write it.
    pub fn set(&self, name: &str, value: &impl Serialize) {
        let mut values = self.values.lock().unwrap();
        let values = values.get_or_insert_with(|| self.file.read().map(|read| read.value).unwrap_or_default());
        values.insert(name.into(), serde_json::to_value(value).unwrap_or_default());
    }

    /// Writes one value, leaving the others as another running copy of the app wrote them.
    pub fn save(&self, name: &str) -> io::Result<()> {
        let value = self.values.lock().unwrap().as_ref().and_then(|values| values.get(name).cloned());
        let Some(value) = value else { return Ok(()) };
        self.file.update(|document: &mut Map<String, Value>| drop(document.insert(name.into(), value)))
    }
}
