//! `FileMode`, which reads and writes chmod text for the permissions dialog.

use cxx_qt_lib::QString;
use fileclaw_sftp::permissions::ModeChange;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        type FileMode = super::FileModeRust;

        /// The permission bits `text`, such as "755" or "u+x", turns on or off. 0 when it
        /// is not a valid change.
        #[qinvokable]
        fn mask(self: &FileMode, text: &QString) -> i32;
        /// Those of the mask's bits that it turns on.
        #[qinvokable]
        fn bits(self: &FileMode, text: &QString) -> i32;
        /// The text for a change; empty for a mask of 0.
        #[qinvokable]
        fn text(self: &FileMode, mask: i32, bits: i32) -> QString;
    }
}

#[derive(Default)]
pub struct FileModeRust;

fn parse(text: &QString) -> ModeChange {
    ModeChange::parse(&text.to_string()).unwrap_or_default()
}

// Permission bits need 12 of an i32's bits, so these casts lose nothing.
impl ffi::FileMode {
    fn mask(&self, text: &QString) -> i32 {
        parse(text).mask() as i32
    }

    fn bits(&self, text: &QString) -> i32 {
        parse(text).bits() as i32
    }

    fn text(&self, mask: i32, bits: i32) -> QString {
        QString::from(ModeChange::new(mask as u32, bits as u32).to_string())
    }
}
