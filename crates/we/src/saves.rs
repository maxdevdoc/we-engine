//! Saved games: any serde type under a slot name ([`Saves`], decision 0036).

use crate::error::{WeError, report_warning};
use crate::page;
use bevy::prelude::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Saves of this game, kept by the browser on the player's device (natively: files in `.we/saves/`).
///
/// ```ignore
/// #[derive(Serialize, Deserialize)]
/// #[serde(crate = "we::serde")]
/// struct Progress { level: u32, gold: u32 }
///
/// fn save(saves: Res<Saves>) { if let Err(e) = saves.write("auto", &Progress { level: 2, gold: 40 }) { /* tell the player */ } }
/// fn load(saves: Res<Saves>) { let p: Option<Progress> = saves.read("auto"); }
/// ```
/// Room for about 5 MB in all. Adding a field later: mark it `#[serde(default)]`, or old saves no longer read.
/// Measured runs and snapshots (`we run`, `we snapshot`) start empty and keep nothing (`?saves=1`: the real ones).
#[derive(Resource, Debug, Default)]
pub struct Saves {
    /// `Some` = kept in memory only.
    memory: Option<Mutex<BTreeMap<String, String>>>,
}

/// One entry of [`Saves::list`].
#[derive(Clone, Debug, PartialEq)]
pub struct SaveSlot {
    pub slot: String,
    /// When it was written, ms since 1970 UTC.
    pub unix_ms: f64,
}

impl Saves {
    /// Saves that live as long as this value (tests, automated runs).
    pub fn in_memory() -> Saves {
        Saves { memory: Some(default()) }
    }

    /// Writes `value` over the slot. `Err` (WE-0716: storage full or switched off) keeps the previous save.
    /// Slot names: letters, digits, `-` and `_`.
    pub fn write<T: Serialize>(&self, slot: &str, value: &T) -> Result<(), WeError> {
        let fail = |detail: String| WeError::SaveFailed { slot: slot.into(), detail };
        if slot.is_empty() || !slot.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
            return Err(fail("slot names are letters, digits, - and _".into()));
        }
        let data = serde_json::to_value(value).map_err(|e| fail(e.to_string()))?;
        let text = json!({ "we": 1, "time": page::unix_ms(), "data": data }).to_string();
        match &self.memory {
            Some(m) => {
                m.lock().unwrap().insert(slot.into(), text);
                Ok(())
            }
            None => match page::save_write(slot, &text) {
                e if e.is_empty() => Ok(()),
                e => Err(fail(e)),
            },
        }
    }

    /// The saved value; `None` if there is none, or it does not read as `T` (then WE-0715 is reported and the slot
    /// stays as it is until written again).
    pub fn read<T: DeserializeOwned>(&self, slot: &str) -> Option<T> {
        let text = self.text(slot)?;
        let r = serde_json::from_str::<Value>(&text).and_then(|mut v| serde_json::from_value(v["data"].take()));
        r.map_err(|e| report_warning(&WeError::SaveUnreadable { slot: slot.into(), detail: e.to_string() })).ok()
    }

    pub fn delete(&self, slot: &str) {
        match &self.memory {
            Some(m) => {
                m.lock().unwrap().remove(slot);
            }
            None => page::save_delete(slot),
        }
    }

    /// All slots by name.
    pub fn list(&self) -> Vec<SaveSlot> {
        let names = match &self.memory {
            Some(m) => m.lock().unwrap().keys().cloned().collect(),
            None => page::save_list(),
        };
        let time = |slot: &str| serde_json::from_str::<Value>(&self.text(slot)?).ok()?["time"].as_f64();
        names.into_iter().map(|slot| SaveSlot { unix_ms: time(&slot).unwrap_or(0.0), slot }).collect()
    }

    fn text(&self, slot: &str) -> Option<String> {
        match &self.memory {
            Some(m) => m.lock().unwrap().get(slot).cloned(),
            None => page::save_read(slot),
        }
    }
}

pub(crate) fn build(app: &mut App, cfg: &crate::RunConfig) {
    let real = cfg.get("saves").map_or(cfg.run.is_none() && !cfg.deterministic(), |v| v != "0");
    app.insert_resource(if real { Saves::default() } else { Saves::in_memory() });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Progress {
        name: String,
        at: [f32; 3],
        #[serde(default)]
        gold: u32,
    }

    #[test]
    fn write_read_list_delete_and_damage() {
        let s = Saves::in_memory();
        let p = Progress { name: "Ёж <b>".into(), at: [1.5, 0.0, -2.25], gold: 7 };
        assert_eq!(s.read::<Progress>("auto"), None);
        s.write("auto", &p).unwrap();
        s.write("слот-2", &p).unwrap();
        assert_eq!(s.read::<Progress>("auto"), Some(p));
        let l = s.list();
        assert_eq!(l.iter().map(|x| x.slot.as_str()).collect::<Vec<_>>(), ["auto", "слот-2"]);
        assert!(l[0].unix_ms > 1.7e12);
        // a save from before `gold` existed, one of another shape, a cut one
        let put = |t: &str| s.memory.as_ref().unwrap().lock().unwrap().insert("auto".into(), t.into());
        put(r#"{"we":1,"time":1,"data":{"name":"a","at":[0,0,0]}}"#);
        assert_eq!(s.read::<Progress>("auto").unwrap().gold, 0);
        put(r#"{"we":1,"time":1,"data":[1]}"#);
        assert_eq!(s.read::<Progress>("auto"), None);
        put(r#"{"we":1,"ti"#);
        assert_eq!(s.read::<Progress>("auto"), None);
        assert_eq!(s.list()[0].unix_ms, 0.0);
        s.delete("auto");
        assert_eq!(s.list().len(), 1);
        for bad in ["", "a/b", "../x", "a b"] {
            assert_eq!(s.write(bad, &1).unwrap_err().code(), "WE-0716");
        }
    }
}
