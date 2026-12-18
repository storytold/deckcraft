//! Renaming a slide master (Rename, with the master chosen in Slide Master view): the name of its
//! design, which a presentation file keeps as its theme's name (`a:theme name`) and shows with the master.

use super::{Arc, Result, Session, Value, bad, master_index, ok, opt_usize_param, str_param};

pub(super) fn rename_master(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let mi = opt_usize_param(p, "master", "master.rename")?.unwrap_or_else(|| master_index(&st.doc, &st.selection));
    let name = str_param(p, "name").filter(|n| !n.trim().is_empty()).ok_or_else(|| bad("master.rename", "missing `name`"))?.to_string();
    s.edit(|doc, _| {
        let m = Arc::make_mut(doc.masters.get_mut(mi).ok_or_else(|| bad("master.rename", "no such master"))?);
        m.theme.name = name.clone();
        m.name = name;
        Ok(())
    })?;
    ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Session;

    /// With the master chosen, Rename renames the master and its theme, not its first layout, and the
    /// saved file keeps the name.
    #[test]
    fn a_master_is_renamed_and_its_file_keeps_the_name() {
        let mut s = Session::with_new();
        s.execute("view.slideMaster", &json!({"master": 0})).unwrap();
        let layouts = |s: &Session| s.doc().unwrap().doc.masters[0].layouts.iter().map(|l| l.name.clone()).collect::<Vec<_>>();
        let before = layouts(&s);
        s.execute("master.rename", &json!({"name": "Quarterly"})).unwrap();
        assert_eq!(layouts(&s), before);
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.masters[0].name.as_str(), doc.masters[0].theme.name.as_str()), ("Quarterly", "Quarterly"));
        let back = deckcraft_pptx::import(&deckcraft_pptx::export(doc).unwrap()).unwrap();
        assert_eq!((back.masters[0].name.as_str(), back.masters[0].theme.name.as_str()), ("Quarterly", "Quarterly"));
        assert!(s.execute("master.rename", &json!({"name": " "})).is_err());
        assert_eq!(s.doc().unwrap().doc.masters[0].name, "Quarterly");
    }
}
