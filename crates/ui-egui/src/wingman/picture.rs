use super::{Action, SlideApp, Value, json};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

const LIMIT: u64 = 16 * 1024 * 1024;
pub(super) const PLACE: Action = Action::new("picture.useAttachment", "Pictures", true, "use:string rect?:rect ids?:ids index?:index all?:boolean");
pub(crate) struct Picture {
    doc: u64,
    name: String,
    bytes: Vec<u8>,
}
impl SlideApp {
    pub(crate) fn take_wingman_picture(&mut self) {
        use craft::host::Picked;
        let Some((uid, ticket)) = self.wingman_pick else { return };
        let Some(answer) = self.host.files().take_answer(ticket) else { return };
        self.wingman_pick = None;
        if !self.session.active().is_some_and(|d| d.uid == uid) {
            return;
        }
        let result = match answer {
            Picked::Paths(paths) => paths.first().map(|path| Picture::load(uid, path)),
            Picked::Contents(files) => files.into_iter().next().map(|(name, bytes)| Picture::from_bytes(uid, Path::new(&name), bytes)),
            Picked::Cancelled => None,
            Picked::Failed(e) | Picked::Unavailable(e) => Some(Err(e)),
            _ => Some(Err("The file picker did not return an image".into())),
        };
        match result {
            Some(Ok(pic)) => {
                self.wingman_picture = Some(pic);
                self.picture_revision = self.picture_revision.wrapping_add(1);
            }
            Some(Err(e)) => self.set_status(e),
            None => {}
        }
    }
    pub(super) fn attachment_info(&self) -> Option<Value> {
        let pic = self.wingman_picture.as_ref()?;
        (self.session.active()?.uid == pic.doc).then(|| json!({"name":pic.name,"bytes":pic.bytes.len()}))
    }
    pub(super) fn picture_bar(&mut self, ui: &mut egui::Ui) {
        let Some(uid) = self.session.active().map(|d| d.uid) else { return };
        if self.wingman_picture.as_ref().is_some_and(|p| p.doc != uid) {
            self.wingman_picture = None;
        }
        ui.horizontal_wrapped(|ui| {
            let files = self.host.files();
            if ui.add_enabled(files.can_pick() && self.wingman_pick.is_none(), egui::Button::new("Attach picture…")).clicked() {
                let pick = craft::host::PickRequest::open("picture").filter("Pictures", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"]);
                self.wingman_pick = Some((uid, files.pick(pick)));
            }
            if let Some(pic) = &self.wingman_picture {
                ui.label(&pic.name);
                if ui.add_enabled(self.wingman_pick.is_none(), egui::Button::new("Remove attachment")).clicked() {
                    self.wingman_picture = None;
                    self.picture_revision = self.picture_revision.wrapping_add(1);
                }
            }
        });
    }
    pub(super) fn check_background_index(&self, args: &Value) -> Result<(), String> {
        if (args.get("index").is_some() || args["all"] == true)
            && self.session.active().is_some_and(|d| d.selection.target != deckcraft_engine::Target::Slides)
        {
            return Err("Close Master View before targeting slides by index or applying to all slides".into());
        }
        if let Some(i) = args.get("index")
            && !i.as_u64().is_some_and(|i| self.session.active().is_some_and(|d| i < d.doc.slides.len() as u64))
        {
            return Err("No such background slide".into());
        }
        Ok(())
    }
    pub(super) fn place_picture(&mut self, args: &Value) -> Result<Value, String> {
        PLACE.validate(args)?;
        let pic = self
            .wingman_picture
            .as_ref()
            .filter(|p| self.session.active().is_some_and(|d| d.uid == p.doc))
            .ok_or("Attach a picture to this presentation first")?;
        let (id, field, allowed): (&str, &str, &[&str]) = match args["use"].as_str() {
            Some("insert") => ("insert.picture", "data", &["rect"]),
            Some("replace") => ("picture.change", "data", &["ids"]),
            Some("shapeFill") => ("shape.fill", "picture", &["ids"]),
            Some("background") => ("design.background", "picture", &["index", "all"]),
            _ => return Err("Use insert, replace, shapeFill or background".into()),
        };
        if id == "design.background" {
            self.check_background_index(args)?;
        }
        if id == "picture.change" {
            let d = self.session.active().ok_or("No active presentation")?;
            let ids = if let Some(values) = args["ids"].as_array() {
                values
                    .iter()
                    .map(|v| v.as_u64().and_then(|i| u32::try_from(i).ok()).map(deckcraft_model::ShapeId).ok_or("Invalid shape ID"))
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                d.selection.shapes.clone()
            };
            if ids.is_empty() || !ids.iter().all(|i| d.shape(*i).is_some_and(|s| matches!(s.kind, deckcraft_model::ShapeKind::Picture { .. }))) {
                return Err("Select existing picture shapes to replace".into());
            }
        }
        let mut payload = json!({});
        for (k, v) in args.as_object().ok_or("Expected an object")? {
            if k == "use" {
                continue;
            }
            if !allowed.contains(&k.as_str()) {
                return Err(format!("{k} does not apply to {id}"));
            }
            payload[k] = v.clone();
        }
        if field == "data" {
            payload["name"] = json!(pic.name);
        }
        payload[field] = json!(deckcraft_engine::cmd::base64_encode(&pic.bytes));
        self.run(id, payload)
    }
}
impl Picture {
    fn load(doc: u64, path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        if !file.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("Choose a regular image file".into());
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        Self::from_bytes(doc, path, bytes)
    }
    fn from_bytes(doc: u64, path: &Path, bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() as u64 > LIMIT {
            return Err("Pictures must be at most 16 MiB".into());
        }
        let (w, h) = image::ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?
            .into_dimensions()
            .map_err(|e| e.to_string())?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 16_000_000 {
            return Err("Pictures must be at most 16 megapixels".into());
        }
        Ok(Self { doc, name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(), bytes })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use craft_wingman::Host;
    #[test]
    fn unusable_destinations_do_not_allocate_media() -> Result<(), String> {
        let mut h = crate::test_harness::harness(deckcraft_engine::Session::with_new(), crate::Services::default());
        let app = h.state_mut();

        app.run("slide.new", json!({"layout":"blank"}))?;
        let item = app.run("insert.textBox", json!({"text":"keep"}))?;
        let doc = app.session.active().ok_or("missing deck")?;
        let before = doc.doc.media.len();
        app.wingman_picture = Some(Picture { doc: doc.uid, name: "fixture.png".into(), bytes: Vec::new() });
        assert!(app.call("picture_useAttachment", &json!({"use":"replace","ids":[item["id"]]})).is_err());
        assert!(app.call("picture_useAttachment", &json!({"use":"background","index":999})).is_err());
        assert_eq!(app.session.active().ok_or("missing deck")?.doc.media.len(), before);
        Ok(())
    }
}
