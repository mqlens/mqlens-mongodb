//! Documents as a table, a tree or JSON.

use crate::document_tree::{DocumentTree, OpenDocument};
use crate::documents::Documents;
use crate::highlight;
use crate::language::t;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState},
    table::{DataTable, TableEvent, TableState},
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription, Window, div,
    relative,
};
use mqlens_core::connect::Page;
use mqlens_core::query_text::{Document, to_text};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum ShownAs {
    Table,
    Tree,
    Json,
}

pub struct Results {
    label: SharedString,
    shown_as: ShownAs,
    page: Option<Shown>,
}

struct Shown {
    /// How many documents come before these.
    skip: u64,
    documents: Rc<[Document]>,
    table: Entity<TableState<Documents>>,
    _select: Subscription,
    tree: Option<(Entity<DocumentTree>, Subscription)>,
    /// Written when first looked at.
    json: Option<Entity<EditorState>>,
}

impl EventEmitter<OpenDocument> for Results {}

/// Documents as text to read, one after the other.
pub fn json(documents: &[Document], window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let texts: Vec<String> = documents.iter().map(to_text).collect();
    cx.new(|cx| {
        let mut json = EditorState::new(window, cx)
            .soft_wrap(false)
            .default_value(texts.join("\n"));
        json.set_highlighter_factory(highlight::factory(), cx);
        json
    })
}

impl Results {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            shown_as: ShownAs::Table,
            page: None,
        }
    }

    pub fn documents(&self) -> &[Document] {
        self.page.as_ref().map_or(&[], |page| &page.documents)
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.page = None;
        cx.notify();
    }

    pub fn show(&mut self, mut page: Page, skip: u64, window: &mut Window, cx: &mut Context<Self>) {
        let documents = std::mem::take(&mut page.documents).into();
        let table = cx.new(|cx| TableState::new(Documents::new(page), window, cx).sortable(false));
        let select = cx.subscribe(&table, |_, _, event, cx| {
            if let TableEvent::SelectRow(row) = event {
                cx.emit(OpenDocument(*row));
            }
        });
        self.page = Some(Shown {
            skip,
            documents,
            table,
            _select: select,
            tree: None,
            json: None,
        });
        self.fill_view(window, cx);
    }

    /// Makes what the chosen view shows, if this page has not been shown so yet.
    fn fill_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        match self.shown_as {
            ShownAs::Tree if page.tree.is_none() => {
                let (documents, skip) = (page.documents.clone(), page.skip);
                let tree = cx.new(|cx| DocumentTree::new(documents, skip, cx));
                let open = cx.subscribe(&tree, |_, _, event: &OpenDocument, cx| {
                    cx.emit(OpenDocument(event.0))
                });
                page.tree = Some((tree, open));
            }
            ShownAs::Json if page.json.is_none() => {
                page.json = Some(json(&page.documents, window, cx));
            }
            _ => {}
        }
        cx.notify();
    }

    /// The buttons that choose a view.
    pub fn render_views(this: &Entity<Self>, cx: &App) -> impl IntoElement + use<> {
        let chosen = this.read(cx).shown_as;
        let view = |id: &'static str, name: &'static str, icon, shown_as: ShownAs| {
            let this = this.clone();
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .label(name)
                .selected(chosen == shown_as)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.shown_as = shown_as;
                        this.fill_view(window, cx);
                        cx.notify();
                    })
                })
        };
        h_flex()
            .flex_none()
            .gap(gpui_kit::px(4.))
            .child(view(
                "view-table",
                t("Table"),
                IconName::Table2,
                ShownAs::Table,
            ))
            .child(view(
                "view-tree",
                t("Tree"),
                IconName::ListTree,
                ShownAs::Tree,
            ))
            .child(view("view-json", "JSON", IconName::Braces, ShownAs::Json))
    }
}

impl Render for Results {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.page.as_ref().map(|page| {
            let body = match (self.shown_as, &page.json, &page.tree) {
                (ShownAs::Tree, _, Some((tree, _))) => tree.clone().into_any_element(),
                (ShownAs::Json, Some(json), _) => Editor::new(json)
                    .readonly(true)
                    .bordered(false)
                    .aria_label(t("Documents as JSON"))
                    .font_family(cx.theme().mono_font_family.clone())
                    .h(relative(1.))
                    .into_any_element(),
                _ => DataTable::new(&page.table)
                    .bordered(false)
                    .into_any_element(),
            };
            div()
                .id("documents")
                .role(Role::Group)
                .aria_label(self.label.clone())
                .test_support()
                .size_full()
                .child(body)
        }))
    }
}
