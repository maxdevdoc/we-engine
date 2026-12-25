//! The page side of the interface, sound files and saves (`page.js`), with native stand-ins of the same signatures:
//! natively the interface is not drawn and files do not sound; saves go to files.

#[cfg(target_arch = "wasm32")]
mod imp {
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(module = "/src/page.js")]
    extern "C" {
        pub fn ui_apply(state: &str, silent: bool);
        pub fn ui_events() -> Vec<String>;
        pub fn sound_send(json: &str);
        pub fn sound_events() -> Vec<String>;
        pub fn save_write(slot: &str, text: &str) -> String;
        pub fn save_read(slot: &str) -> Option<String>;
        pub fn save_delete(slot: &str);
        pub fn save_list() -> Vec<String>;
        pub fn unix_ms() -> f64;
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::path::PathBuf;

    pub fn ui_apply(_: &str, _: bool) {}
    pub fn ui_events() -> Vec<String> {
        Vec::new()
    }
    pub fn sound_send(_: &str) {}
    pub fn sound_events() -> Vec<String> {
        Vec::new()
    }
    fn file(slot: &str) -> PathBuf {
        PathBuf::from(".we/saves").join(format!("{slot}.json"))
    }
    /// Empty = written, else why not.
    pub fn save_write(slot: &str, text: &str) -> String {
        // aside first: a crash while writing leaves the previous save whole
        let (to, tmp) = (file(slot), file(slot).with_extension("tmp"));
        let r = std::fs::create_dir_all(".we/saves").and_then(|_| std::fs::write(&tmp, text)).and_then(|_| std::fs::rename(&tmp, &to));
        r.err().map_or(String::new(), |e| e.to_string())
    }
    pub fn save_read(slot: &str) -> Option<String> {
        std::fs::read_to_string(file(slot)).ok()
    }
    pub fn save_delete(slot: &str) {
        let _ = std::fs::remove_file(file(slot));
    }
    pub fn save_list() -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(".we/saves")
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.file_name().to_str()?.strip_suffix(".json")?.to_string()))
            .collect();
        v.sort();
        v
    }
    pub fn unix_ms() -> f64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
    }
}

pub(crate) use imp::*;
