//! Live, maintainable map of DeckCraft's engine and UI capabilities.
//!
//! Built directly from `deckcraft_engine::cmd::command_specs()`, `crate::app::catalog::UI_COMMANDS`,
//! and `super::policy` so command additions, renames, or policy changes cannot silently drift.

use deckcraft_engine::Session;
use deckcraft_engine::cmd::{CommandSpec, command_specs};

use super::policy::{is_allowlisted_command, is_privileged_approval_command};
use crate::app::catalog::UI_COMMANDS;

/// High-level functional domain used for organizing capabilities and filtering assistant prompts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CapabilityDomain {
    Slides,
    DesignAndTheme,
    ObjectsAndShapes,
    TextAndFormatting,
    Tables,
    ChartsAndSmartArt,
    PicturesAndMedia,
    TransitionsAndAnimations,
    ArrangeAndGuides,
    MastersAndLayouts,
    CommentsAndReview,
    FilesAndExport,
    Inspection,
    ViewAndApp,
}

impl CapabilityDomain {
    /// Human-readable title for the domain.
    pub fn title(self) -> &'static str {
        match self {
            Self::Slides => "Slides & Sections",
            Self::DesignAndTheme => "Themes & Backgrounds",
            Self::ObjectsAndShapes => "Shapes, Links & Objects",
            Self::TextAndFormatting => "Text & Formatting",
            Self::Tables => "Tables",
            Self::ChartsAndSmartArt => "Charts & SmartArt",
            Self::PicturesAndMedia => "Pictures & Media",
            Self::TransitionsAndAnimations => "Transitions & Animations",
            Self::ArrangeAndGuides => "Arrange & Guides",
            Self::MastersAndLayouts => "Masters & Layouts",
            Self::CommentsAndReview => "Comments & Review",
            Self::FilesAndExport => "Files, Save & Export",
            Self::Inspection => "Inspection (Read-only)",
            Self::ViewAndApp => "View, Dialogs & App Chrome",
        }
    }

    /// Compact curated command cheatsheet for this domain, injected only when relevant to the user's request.
    pub fn compact_prompt_lines(self) -> &'static str {
        match self {
            Self::Slides => {
                "- Slides: \"slide.new\" {\"layout?\": \"title\"|\"titleAndContent\"|\"sectionHeader\"|\"twoContent\"|\"comparison\"|\"titleOnly\"|\"blank\", \"at?\": idx, \"title?\": str, \"body?\": str} | \"slide.fromOutline\" {\"text\": \"# Slide\\n- Bullet\", \"markdown\": true} | \"slide.go\" {\"index\": 0-based} | \"slide.duplicate\" {\"index?\": idx} | \"slide.delete\" {\"index?\": idx} | \"slide.move\" {\"from\": idx, \"to\": idx} | \"slide.layout\" {\"layout\": kind, \"index?\": idx} | \"slide.notes\" {\"text\": str, \"index?\": idx} | \"slide.hide\" {\"hidden?\": bool, \"index?\": idx} | \"section.add\" {\"name\": str, \"at?\": idx}"
            }
            Self::DesignAndTheme => {
                "- Design: \"design.theme\" {\"name\": theme_name} | \"design.variant\" {\"index\": 0..3} | \"design.colors\" {\"colors\": {\"dk1\": \"#RRGGBB\", \"lt1\": \"#RRGGBB\", \"accent1\": \"#RRGGBB\"}} | \"design.fonts\" {\"heading\": str, \"body\": str} | \"design.background\" {\"color?\": \"#RRGGBB\", \"gradient?\": {\"stops\": [[0.0,\"#RRGGBB\"],[1.0,\"#RRGGBB\"]], \"kind\": \"linear\", \"angle\": 90}, \"all?\": bool, \"index?\": idx} | \"design.slideSize\" {\"preset?\": \"widescreen\"|\"standard\"}"
            }
            Self::ObjectsAndShapes => {
                "- Objects: \"shape.insert\" {\"preset\": \"rect\"|\"roundRect\"|\"ellipse\"|\"triangle\"|\"rightArrow\"|\"star5\", \"rect\": [x,y,w,h], \"text?\": str} | \"shape.fill\" {\"color?\": \"#RRGGBB\"|\"accent1\", \"none?\": true, \"ids?\": [id]} | \"shape.line\" {\"color?\": \"#RRGGBB\", \"none?\": true, \"width?\": pt, \"ids?\": [id]} | \"shape.setBounds\" {\"x\": pt, \"y\": pt, \"w\": pt, \"h\": pt, \"ids?\": [id]} | \"shape.effects\" {\"shadow?\": bool, \"ids?\": [id]} | \"edit.select\" {\"ids\": [id]} | \"edit.delete\" {\"ids?\": [id]} | \"insert.hyperlink\" {\"url\": \"https://...\", \"ids?\": [id]}"
            }
            Self::TextAndFormatting => {
                "- Text/Format: \"insert.textBox\" {\"rect\": [x,y,w,h], \"text?\": str} | \"text.set\" {\"id?\": shape_id, \"text\": str, \"cell?\": [r,c]} | \"format.font\" {\"name\": str} | \"format.size\" {\"size\": pt} | \"format.color\" {\"color\": \"#RRGGBB\"} | \"format.bold\" {\"on\": bool} | \"format.italic\" {\"on\": bool} | \"format.align\" {\"align\": \"left\"|\"center\"|\"right\"|\"justify\"} | \"format.bullets\" {\"on?\": bool} | \"format.numbering\" {\"on?\": bool} | \"text.replace\" {\"find\": str, \"replace\": str}"
            }
            Self::Tables => {
                "- Tables: \"insert.table\" {\"rows\": n, \"cols\": n, \"rect?\": [x,y,w,h]} | \"text.set\" {\"id\": table_id, \"cell\": [r,c], \"text\": str} | \"table.insertRowBelow\" {\"id?\": id} | \"table.insertColumnRight\" {\"id?\": id} | \"table.deleteRow\" {\"id?\": id} | \"table.deleteColumn\" {\"id?\": id} | \"table.cellFill\" {\"color\": \"#RRGGBB\"} | \"table.merge\" {} | \"table.style\" {\"style\": str}"
            }
            Self::ChartsAndSmartArt => {
                "- Charts/SmartArt: \"insert.chart\" {\"type?\": \"column\"|\"bar\"|\"line\"|\"pie\"|\"doughnut\"|\"area\", \"rect?\": [x,y,w,h], \"categories\": [\"Q1\",\"Q2\"], \"series\": [{\"name\": \"S1\", \"values\": [10,20]}]} | \"chart.data\" {\"id?\": id, \"categories\": [...], \"series\": [...]} | \"chart.type\" {\"type\": str, \"id?\": id} | \"insert.smartArt\" {\"kind\": \"list\"|\"process\"|\"cycle\"|\"hierarchy\"|\"pyramid\"|\"matrix\", \"items\": [\"Step 1\",\"Step 2\"]} | \"smartArt.addNode\" {\"text\": str}"
            }
            Self::PicturesAndMedia => {
                "- Pictures: \"insert.picture\" {\"attach_index\": 0, \"rect?\": [x,y,w,h]} (only from user attachments) | \"picture.crop\" {\"rect?\": [l,t,r,b], \"ids?\": [id]} | \"picture.style\" {\"style\": str, \"ids?\": [id]} | \"picture.reset\" {\"ids?\": [id]} (audio/video from disk is unavailable to the assistant)"
            }
            Self::TransitionsAndAnimations => {
                "- Motion: \"transition.set\" {\"kind\": \"none\"|\"morph\"|\"fade\"|\"push\"|\"wipe\"|\"split\"|\"reveal\"|\"cut\"|\"randomBar\"|\"shape\"|\"uncover\"|\"cover\"|\"flash\", \"duration?\": ms, \"index?\": idx} | \"transition.applyAll\" {} | \"animation.add\" {\"effect\": \"fade\"|\"fly\"|\"zoom\"|\"wipe\"|\"appear\"|\"spin\"|\"pulse\", \"class?\": \"entrance\"|\"emphasis\"|\"exit\", \"start?\": \"onClick\"|\"withPrevious\"|\"afterPrevious\", \"duration?\": ms, \"ids?\": [id]} | \"animation.clear\" {\"index?\": idx}"
            }
            Self::ArrangeAndGuides => {
                "- Arrange: \"arrange.align\" {\"edge\": \"left\"|\"center\"|\"right\"|\"top\"|\"middle\"|\"bottom\", \"ids?\": [id]} | \"arrange.distribute\" {\"axis\": \"horizontal\"|\"vertical\", \"ids?\": [id]} | \"arrange.bringToFront\" {\"ids?\": [id]} | \"arrange.sendToBack\" {\"ids?\": [id]} | \"arrange.group\" {\"ids?\": [id]} | \"arrange.ungroup\" {\"ids?\": [id]}"
            }
            Self::MastersAndLayouts => {
                "- Masters: \"view.slideMaster\" {} | \"view.closeMaster\" {} | \"master.insertLayout\" {\"name?\": str} | \"master.insertPlaceholder\" {\"kind\": str}"
            }
            Self::CommentsAndReview => {
                "- Comments: \"comment.list\" {} | \"comment.add\" {\"text\": str, \"index?\": idx} | \"comment.reply\" {\"id\": str, \"text\": str} | \"comment.resolve\" {\"id\": str} | \"comment.delete\" {\"id\": str}"
            }
            Self::FilesAndExport => {
                "- Files (require explicit user approval when touching disk): \"file.new\" {\"theme?\": name, \"blank?\": bool} | \"file.save\" {} | \"file.saveAs\" {\"path\": str} | \"file.export\" {\"path\": str, \"format?\": \"png\"|\"jpeg\"|\"pdf\"|\"pptx\", \"slide?\": idx, \"all?\": bool}"
            }
            Self::Inspection => {
                "- Inspect: \"document.inspect\" {} | \"slide.inspect\" {\"index?\": idx} | \"shape.inspect\" {\"id\": id} | \"text.get\" {\"id\": id} | \"design.themes\" {} | \"animation.get\" {\"slide?\": idx}"
            }
            Self::ViewAndApp => "",
        }
    }
}

/// Whether the AI Assistant can invoke a command automatically, must ask the user first, or cannot call it at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityAccess {
    Allowed,
    RequiresApproval,
    UnavailableToAssistant,
}

/// Where a capability entry originated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilitySource {
    Engine,
    UiOnly,
}

/// One documented entry in the DeckCraft capability map.
#[derive(Clone, Debug)]
pub struct CapabilityEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub location: String,
    pub source: CapabilitySource,
    pub domain: CapabilityDomain,
    pub params: &'static str,
    pub state_dependency: String,
    pub mutates_document: bool,
    pub undoable: bool,
    pub access: CapabilityAccess,
    pub limitations: &'static str,
}

/// Builds the complete capability map from the live engine command registry and UI command catalog.
pub fn build_full_capability_map(session: &Session) -> Vec<CapabilityEntry> {
    let mut entries = Vec::new();
    for spec in command_specs() {
        entries.push(entry_from_engine_spec(spec, session));
    }
    for ui_cmd in UI_COMMANDS {
        entries.push(CapabilityEntry {
            id: ui_cmd.id,
            label: ui_cmd.label,
            location: ui_location(ui_cmd.id),
            source: CapabilitySource::UiOnly,
            domain: CapabilityDomain::ViewAndApp,
            params: ui_cmd.params,
            state_dependency: "UI shell state (not directly editable as presentation content).".to_owned(),
            mutates_document: false,
            undoable: false,
            access: CapabilityAccess::UnavailableToAssistant,
            limitations: "UI-only control; not exposed to the AI assistant allowlist.",
        });
    }
    entries
}

/// Renders compact capability descriptions for the requested domains only.
pub fn render_capabilities_for_domains(domains: &[CapabilityDomain]) -> String {
    let mut lines = Vec::new();
    for domain in domains {
        let block = domain.compact_prompt_lines();
        if !block.is_empty() {
            lines.push(block);
        }
    }
    lines.join("\n")
}

/// Classifies an engine command ID into a capability domain.
pub fn classify_domain(id: &str) -> CapabilityDomain {
    if matches!(
        id,
        "document.inspect"
            | "slide.inspect"
            | "slide.actions"
            | "slide.colorAt"
            | "shape.inspect"
            | "shape.presets"
            | "text.get"
            | "format.state"
            | "font.used"
            | "comment.list"
            | "design.themes"
            | "design.variants"
            | "design.ideas"
            | "transition.list"
            | "animation.list"
            | "animation.get"
            | "picture.styles"
            | "picture.recolors"
            | "guide.list"
            | "insert.icons"
            | "file.info"
            | "file.properties"
            | "file.templates"
    ) {
        return CapabilityDomain::Inspection;
    }

    match id {
        "insert.table" => return CapabilityDomain::Tables,
        "insert.chart" | "insert.smartArt" => return CapabilityDomain::ChartsAndSmartArt,
        "insert.picture" | "insert.audio" | "insert.video" => return CapabilityDomain::PicturesAndMedia,
        "insert.textBox" => return CapabilityDomain::TextAndFormatting,
        "view.slideMaster" | "view.closeMaster" | "view.handoutMaster" | "view.notesMaster" => return CapabilityDomain::MastersAndLayouts,
        _ => {}
    }

    match id.split('.').next().unwrap_or("") {
        "slide" | "section" => CapabilityDomain::Slides,
        "design" => CapabilityDomain::DesignAndTheme,
        "transition" | "animation" => CapabilityDomain::TransitionsAndAnimations,
        "table" => CapabilityDomain::Tables,
        "chart" | "smartArt" => CapabilityDomain::ChartsAndSmartArt,
        "picture" | "media" => CapabilityDomain::PicturesAndMedia,
        "arrange" | "guide" => CapabilityDomain::ArrangeAndGuides,
        "master" | "handout" | "notes" => CapabilityDomain::MastersAndLayouts,
        "comment" | "review" => CapabilityDomain::CommentsAndReview,
        "text" | "format" | "font" => CapabilityDomain::TextAndFormatting,
        "file" => CapabilityDomain::FilesAndExport,
        "shape" | "edit" | "selection" | "insert" => CapabilityDomain::ObjectsAndShapes,
        _ => CapabilityDomain::ViewAndApp,
    }
}

fn entry_from_engine_spec(spec: &CommandSpec, _session: &Session) -> CapabilityEntry {
    let location = if spec.menu.is_empty() { "Engine / Context / Shortcut".to_owned() } else { spec.menu.join(" › ") };
    let access = if is_privileged_approval_command(spec.id) {
        CapabilityAccess::RequiresApproval
    } else if is_allowlisted_command(spec.id) {
        CapabilityAccess::Allowed
    } else {
        CapabilityAccess::UnavailableToAssistant
    };
    let state_dependency = spec.acts_on().unwrap_or_else(|| "Active presentation state (or none).".to_owned());
    let limitations = match access {
        CapabilityAccess::RequiresApproval => "Touches files on disk; queued for explicit user approval before running.",
        CapabilityAccess::UnavailableToAssistant => "Not in the assistant allowlist (system/media/show/external action).",
        CapabilityAccess::Allowed => {
            if spec.id == "insert.picture" || spec.id == "shape.fill" {
                "Binary image data must come from a user attachment via `attach_index`, not raw base64 or disk path."
            } else if spec.id == "insert.hyperlink" || spec.id == "shape.action" {
                "Only http://, https://, or mailto: URLs are permitted."
            } else {
                "Standard validation applies; no direct filesystem paths."
            }
        }
    };
    CapabilityEntry {
        id: spec.id,
        label: spec.label,
        location,
        source: CapabilitySource::Engine,
        domain: classify_domain(spec.id),
        params: spec.params,
        state_dependency,
        mutates_document: spec.journal,
        undoable: spec.undoable,
        access,
        limitations,
    }
}

fn ui_location(id: &str) -> String {
    if id.starts_with("view.") {
        "View Tab / Status Bar".to_owned()
    } else if id.starts_with("show.") {
        "Slide Show Tab / Controls".to_owned()
    } else if id.starts_with("app.") {
        "File Backstage / Title Bar / Dialog".to_owned()
    } else if id.starts_with("tool.") {
        "Drawing / Selection Tools".to_owned()
    } else {
        "UI Chrome".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_map_covers_all_engine_and_ui_commands_without_drift() {
        let session = Session::with_new();
        let map = build_full_capability_map(&session);
        let specs = command_specs();

        assert!(map.len() >= specs.len() + UI_COMMANDS.len());
        for spec in specs {
            let entry = map.iter().find(|e| e.id == spec.id && e.source == CapabilitySource::Engine);
            assert!(entry.is_some(), "Engine command missing from capability map: {}", spec.id);
            let e = entry.unwrap();
            assert!(!e.label.trim().is_empty(), "Empty label for {}", spec.id);
            assert!(!e.location.trim().is_empty(), "Empty location for {}", spec.id);
        }

        for ui_cmd in UI_COMMANDS {
            let entry = map.iter().find(|e| e.id == ui_cmd.id && e.source == CapabilitySource::UiOnly);
            assert!(entry.is_some(), "UI command missing from capability map: {}", ui_cmd.id);
            assert_eq!(entry.unwrap().access, CapabilityAccess::UnavailableToAssistant);
        }
    }

    #[test]
    fn policy_access_matches_capability_map_classification() {
        let session = Session::with_new();
        let map = build_full_capability_map(&session);
        for entry in map.iter().filter(|e| e.source == CapabilitySource::Engine) {
            if is_privileged_approval_command(entry.id) {
                assert_eq!(entry.access, CapabilityAccess::RequiresApproval, "{}", entry.id);
            } else if is_allowlisted_command(entry.id) {
                assert_eq!(entry.access, CapabilityAccess::Allowed, "{}", entry.id);
            } else {
                assert_eq!(entry.access, CapabilityAccess::UnavailableToAssistant, "{}", entry.id);
            }
        }
    }

    #[test]
    fn prints_exact_capability_map_coverage_counts_and_checks_ribbon_samples() {
        let session = Session::with_new();
        let map = build_full_capability_map(&session);
        let engine_total = map.iter().filter(|e| e.source == CapabilitySource::Engine).count();
        let ui_total = map.iter().filter(|e| e.source == CapabilitySource::UiOnly).count();
        let allowed = map.iter().filter(|e| e.access == CapabilityAccess::Allowed).count();
        let approval = map.iter().filter(|e| e.access == CapabilityAccess::RequiresApproval).count();
        let unavailable = map.iter().filter(|e| e.access == CapabilityAccess::UnavailableToAssistant).count();
        println!(
            "CAPABILITY_MAP_COUNTS: total={} engine={} ui_only={} allowed={} requires_approval={} unavailable={}",
            map.len(),
            engine_total,
            ui_total,
            allowed,
            approval,
            unavailable
        );
        assert_eq!(allowed + approval + unavailable, map.len());

        // Cross-check representative ribbon/menu commands against the live registry and expected access.
        let checks = [
            ("slide.new", CapabilityAccess::Allowed, true),
            ("transition.set", CapabilityAccess::Allowed, true),
            ("animation.add", CapabilityAccess::Allowed, true),
            ("insert.chart", CapabilityAccess::Allowed, true),
            ("insert.table", CapabilityAccess::Allowed, true),
            ("insert.picture", CapabilityAccess::Allowed, true),
            ("file.export", CapabilityAccess::RequiresApproval, false),
            ("file.saveAs", CapabilityAccess::RequiresApproval, false),
            ("app.aiAssistant", CapabilityAccess::UnavailableToAssistant, false),
            ("show.start", CapabilityAccess::UnavailableToAssistant, false),
        ];
        for (id, expected_access, expected_undoable) in checks {
            let e = map.iter().find(|entry| entry.id == id).unwrap_or_else(|| panic!("missing mapped command {id}"));
            assert_eq!(e.access, expected_access, "access mismatch for {id}");
            assert_eq!(e.undoable, expected_undoable, "undoable mismatch for {id}");
        }
    }
}
