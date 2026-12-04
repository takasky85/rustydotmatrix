//! What is remembered between launches: the open files and where we were in each of them.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionTab {
    pub path: String,
    /// "auto" or a printer profile key.
    pub printer: String,
    /// "width", "page" or "fixed".
    pub zoom_mode: String,
    pub zoom: f32,
    pub page: usize,
    pub rotation: i32,
    pub strip: bool,
    pub deleted: Vec<usize>,
    pub hidden: Vec<usize>,
    pub revealed: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub current: usize,
}

impl Default for Session {
    fn default() -> Self {
        Session { tabs: Vec::new(), current: 0 }
    }
}

/// Window-wide view preferences.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub columns: usize,
    pub continuous: bool,
    pub hide_flagged: bool,
    pub show_thumbs: bool,
    pub thumb_w: f32,
    pub reopen_session: bool,
    pub last_dir: String,
    /// Size of the interface (menus, buttons, text); 1.0 = normal. Pages are not affected.
    pub ui_scale: f32,
    /// File > Open: picture width, newest first, files of every type.
    pub browse_w: f32,
    /// Column the Open window sorts by: name, date, type, size.
    pub browse_sort: u8,
    pub browse_reverse: bool,
    /// "Files of type" in the Open window: printer data, .prn only, all.
    pub browse_kind: u8,
    pub browse_details: bool,
    pub browse_max: bool,
    /// Print-head playback: times real speed, whether the view follows the head, and the noise.
    pub play_speed: f64,
    pub play_follow: bool,
    pub play_sound: bool,
    pub play_volume: f32,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { columns: 1, continuous: true, hide_flagged: false, show_thumbs: true, thumb_w: 112.0, reopen_session: true, last_dir: String::new(), ui_scale: 1.0, browse_w: 150.0, browse_sort: 0, browse_reverse: false, browse_kind: 0, browse_details: false, browse_max: false, play_speed: 1.0, play_follow: true, play_sound: true, play_volume: 0.6 }
    }
}

pub fn to_json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

pub fn from_json<T: Default + for<'a> Deserialize<'a>>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tolerates_junk() {
        let s = Session { tabs: vec![SessionTab { path: "a.prn".into(), page: 3, deleted: vec![1], ..Default::default() }], current: 0 };
        assert_eq!(from_json::<Session>(&to_json(&s)), s);
        assert_eq!(from_json::<Session>("not json"), Session::default());
        assert_eq!(from_json::<Prefs>("{\"columns\":2}").columns, 2);
        assert!(from_json::<Prefs>("{}").continuous);
        assert_eq!(from_json::<Prefs>("{}").ui_scale, 1.0);
    }
}
