use super::{SlideApp, Ui, json, run};
use craft::behavior::{ColumnKey, ColumnWidth, DisplayOrder, ItemSource};
use craft::i18n::Word;
use craft::ui::contract::{ActivateOn, Bind, CollectionEvent, ColumnSpec, Props as _, SelectMode, Show as _, ShowCollection as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::list::{List, ListRow};
use craft::ui::runtime::env::Env;
use craft::ui::text::TextField;
use deckcraft_engine::thesaurus::Sense;
use std::borrow::Cow;

craft::ui::words! {
    struct ThesaurusWords {
        no_synonyms: template "deckcraft.noSynonyms" = "No synonyms for \"{word}\".";
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ThesaurusRow {
    Head(usize),
    Synonym(usize, usize),
}

struct ThesaurusRows<'a> {
    senses: &'a [Sense],
    rows: Vec<ThesaurusRow>,
}

impl DisplayOrder<ThesaurusRow> for ThesaurusRows<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, at: usize) -> ThesaurusRow {
        self.rows[at]
    }

    fn is_section(&self, at: usize) -> bool {
        matches!(self.rows[at], ThesaurusRow::Head(_))
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(match self.rows[at] {
            ThesaurusRow::Head(sense) => &self.senses[sense].word,
            ThesaurusRow::Synonym(sense, synonym) => &self.senses[sense].synonyms[synonym],
        }))
    }
}

impl ItemSource<ThesaurusRow> for ThesaurusRows<'_> {}

/// Looks up the caret word and inserts a picked synonym while text is being edited.
pub(super) fn thesaurus(app: &mut SlideApp, ui: &mut Ui) {
    let hint = Word::plain(tl!("Search for a word"));
    TextField::new(hint, Bind::bound(&mut app.thesaurus_query)).placeholder(hint).sizing(Sizing::FillWidth).show(ui);
    let query = app.thesaurus_query.trim();
    if query.is_empty() {
        Text::new(Word::plain(tl!("Select a word on the slide, or type one above."))).shade(Shade::Muted).show(ui);
        return;
    }
    let senses = deckcraft_engine::thesaurus::lookup(query);
    if senses.is_empty() {
        let words = Env::of(ui).words::<ThesaurusWords>();
        Text::new(words.no_synonyms.fill(&[("word", query)])).shade(Shade::Muted).show(ui);
        return;
    }
    let editing = app.session.active().is_some_and(|st| st.selection.text.is_some());
    let rows = senses
        .iter()
        .enumerate()
        .flat_map(|(sense, words)| {
            std::iter::once(ThesaurusRow::Head(sense)).chain((0..words.synonyms.len()).map(move |synonym| ThesaurusRow::Synonym(sense, synonym)))
        })
        .collect();
    let source = ThesaurusRows { senses: &senses, rows };
    const WORD: ColumnKey = ColumnKey::new("word");
    let out = List::<ThesaurusRow>::new(Word::plain("Synonyms"))
        .select(SelectMode::None)
        .activate(ActivateOn::Click)
        .natural_height(true)
        .sizing(Sizing::Fill)
        .columns(vec![ColumnSpec::new(WORD, Word::plain("Word"), ColumnWidth::fill(1.0))])
        .header(false)
        .show_items(ui, &source, &mut |key, _| match *key {
            ThesaurusRow::Head(sense) => ListRow::new(senses[sense].word.clone()).section_heading().space_above(sense > 0),
            ThesaurusRow::Synonym(sense, synonym) => {
                let text = senses[sense].synonyms[synonym].clone();
                ListRow::new(text.clone()).cell(WORD, text).cell_tip(WORD, Word::plain(if editing { "Insert" } else { "Look up" }))
            }
        });
    for event in out.events {
        if let CollectionEvent::Activate(ThesaurusRow::Synonym(sense, synonym)) = event {
            let synonym = &senses[sense].synonyms[synonym];
            if editing {
                run(app, "review.replaceWord", json!({"with": synonym}));
            }
            app.thesaurus_query.clone_from(synonym);
        }
    }
}
