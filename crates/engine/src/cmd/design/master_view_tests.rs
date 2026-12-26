use serde_json::json;

use crate::{Session, Target};

#[test]
fn a_master_view_command_with_toggle_closes_the_master_it_shows() -> crate::Result<()> {
    let commands = ["view.slideMaster", "view.handoutMaster", "view.notesMaster"];
    for initial in [None, Some(commands[0]), Some(commands[1]), Some(commands[2])] {
        for command in commands {
            let mut s = Session::with_new();
            let slides = s.doc()?.selection.target;
            if let Some(initial) = initial {
                s.execute(initial, &json!({}))?;
            }
            let before = s.doc()?.selection.target;
            let closes = match command {
                "view.slideMaster" => before != slides,
                "view.handoutMaster" => before == Target::Handout,
                _ => before == Target::NotesMaster,
            };
            s.execute(command, &json!({"toggle": true}))?;
            let after = s.doc()?.selection.target;
            if closes {
                assert_eq!(after, slides, "{command} closes from {before:?}");
            } else {
                assert_ne!(after, slides, "{command} opens from {before:?}");
                match command {
                    "view.handoutMaster" => assert_eq!(after, Target::Handout),
                    "view.notesMaster" => assert_eq!(after, Target::NotesMaster),
                    _ => assert!(matches!(after, Target::Master { .. } | Target::Layout { .. })),
                }
            }
            s.execute(command, &json!({}))?;
            let opened = s.doc()?.selection.target;
            assert_ne!(opened, slides);
            s.execute(command, &json!({}))?;
            assert_eq!(s.doc()?.selection.target, opened, "{command} without toggle keeps its view open");
        }
    }
    Ok(())
}
