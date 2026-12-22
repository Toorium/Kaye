//! The popup that brings in an animation from Roblox, by the ID it has there.

use egui::{Id, Key, Modal, TextEdit};

use super::{KayeApp, chrome, theme};

const WIDTH: f32 = 320.0;

/// What's typed so far, or `None` while it's closed.
#[derive(Default)]
pub struct ById {
    typed: Option<String>,
    /// It has only just opened, and nothing has the keyboard yet.
    opening: bool,
}

impl ById {
    pub fn is_open(&self) -> bool {
        self.typed.is_some()
    }

    pub fn open(&mut self) {
        *self = Self { typed: Some(String::new()), opening: true };
    }
}

/// The asset ID in what someone pasted, which can be a link to it, like the one Studio copies
/// or the address of its page. Its ID is the longest number in any of those.
pub fn asset_id(text: &str) -> Option<u64> {
    let numbers = text.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty());
    // The first of two as long, since a page's address ends with a name that can have one.
    let longest = numbers.fold("", |best, n| if n.len() > best.len() { n } else { best });
    longest.parse().ok().filter(|id| *id > 0)
}

pub fn window(app: &mut KayeApp, ctx: &egui::Context) {
    let Some(mut typed) = app.by_id.typed.take() else { return };
    let id = asset_id(&typed);
    let mut import = false;
    let modal = Modal::new(Id::unique("animation_by_id")).frame(chrome::dialog_frame(ctx)).show(ctx, |ui| {
        ui.set_width(WIDTH);
        chrome::dialog_title(ui, "Import Animation");
        ui.add_space(6.0);
        theme::sunken(ui);
        let field = ui.add(TextEdit::singleline(&mut typed).hint_text("Animation ID or link").desired_width(f32::INFINITY));
        if std::mem::take(&mut app.by_id.opening) {
            field.request_focus();
        }
        import = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(8.0);
        chrome::dialog_buttons(ui, |ui| {
            import |= ui.add_enabled(id.is_some(), chrome::main_button("Import")).clicked();
            ui.add(chrome::dialog_button("Cancel")).clicked()
        })
    });
    if let Some(id) = id.filter(|_| import) {
        app.import_animation(ctx, id);
    } else if !modal.inner && !modal.should_close() {
        app.by_id.typed = Some(typed);
    }
}

#[cfg(test)]
mod tests {
    use super::asset_id;

    #[test]
    fn an_id_is_found_in_anything_that_holds_one() {
        for text in [
            "507766388",
            "  507766388 ",
            "rbxassetid://507766388",
            "http://www.roblox.com/asset/?id=507766388",
            "https://create.roblox.com/store/asset/507766388/Idle-2",
            "https://create.roblox.com/dashboard/creations/store/507766388/configure",
        ] {
            assert_eq!(asset_id(text), Some(507766388), "{text}");
        }
        assert_eq!(asset_id(""), None);
        assert_eq!(asset_id("walk"), None);
        assert_eq!(asset_id("0"), None);
    }
}
