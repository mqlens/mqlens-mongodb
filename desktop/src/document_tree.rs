//! A page of documents as a tree, read level by level as it is opened.

use crate::language::{t, tf};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    tree::{TreeEvent, TreeItem, TreeState, tree},
};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, EventEmitter, SharedString, Subscription, Window, div, px};
use mqlens_core::query_text::Document;
use mqlens_core::tree::fields;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct DocumentTree {
    documents: Rc<[Document]>,
    /// How many documents come before these.
    skip: u64,
    state: Entity<TreeState>,
    expanded: HashSet<SharedString>,
    rows: Rc<HashMap<SharedString, Row>>,
    _toggled: Subscription,
}

struct Row {
    name: SharedString,
    value: SharedString,
    kind: SharedString,
    /// Which document this row stands for.
    document: Option<usize>,
}

/// Asks to see this one of the documents.
pub struct OpenDocument(pub usize);

impl EventEmitter<OpenDocument> for DocumentTree {}

impl DocumentTree {
    pub fn new(documents: Rc<[Document]>, skip: u64, cx: &mut Context<Self>) -> Self {
        let state = cx.new(|cx| TreeState::new(cx));
        let toggled = cx.subscribe(&state, |this, _, event, cx| {
            match event {
                TreeEvent::Expanded(id) => this.expanded.insert(id.clone()),
                TreeEvent::Collapsed(id) => this.expanded.remove(id),
            };
            this.rebuild(cx);
        });
        let mut this = Self {
            documents,
            skip,
            state,
            expanded: HashSet::new(),
            rows: Rc::default(),
            _toggled: toggled,
        };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut rows = HashMap::new();
        let items: Vec<TreeItem> = self
            .documents
            .iter()
            .enumerate()
            .map(|(ix, document)| {
                let count = document.len();
                let id = fields(document, &[]).into_iter().find(|f| f.name == "_id");
                let row = Row {
                    name: (self.skip + ix as u64 + 1).to_string().into(),
                    value: id
                        .map_or_else(String::new, |id| format!("_id: {}", id.value))
                        .into(),
                    kind: match count {
                        1 => t("1 field").into(),
                        _ => tf("{count} fields", &[("count", &count.to_string())]).into(),
                    },
                    document: Some(ix),
                };
                let id = format!("tree/{ix}").into();
                self.item(id, row, count > 0, document, &mut Vec::new(), &mut rows)
            })
            .collect();
        self.rows = Rc::new(rows);
        self.state.update(cx, |state, cx| {
            let selected = state.selected_item().map(|item| item.id.clone());
            state.set_items(items, cx);
            let ix = selected.and_then(|id| state.index_of(&id));
            state.set_selected_index(ix, cx);
        });
        cx.notify();
    }

    fn item(
        &self,
        id: SharedString,
        row: Row,
        nested: bool,
        document: &Document,
        path: &mut Vec<usize>,
        rows: &mut HashMap<SharedString, Row>,
    ) -> TreeItem {
        let label = [&row.name, &row.value, &row.kind].map(|part| part.as_ref());
        let item = TreeItem::new(id.clone(), label.join(", ")).folder(nested);
        rows.insert(id.clone(), row);
        if !nested || !self.expanded.contains(&id) {
            return item;
        }
        let mut children = Vec::new();
        for (ix, field) in fields(document, path).into_iter().enumerate() {
            let row = Row {
                name: field.name.into(),
                value: field.value.into(),
                kind: field.kind.into(),
                document: None,
            };
            path.push(ix);
            let id = format!("{id}/{ix}").into();
            children.push(self.item(id, row, field.nested, document, path, rows));
            path.pop();
        }
        item.expanded(true).children(children)
    }
}

impl Render for DocumentTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        let this = cx.entity();
        tree(&self.state, move |_, entry, _, _, cx| {
            let item = entry.item();
            let chevron = if entry.is_expanded() {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            let muted = cx.theme().muted_foreground;
            let line = ListItem::new(item.id.clone())
                .h(px(28.))
                .py_0()
                .px(px(16.))
                .pl(px(10. + 18. * entry.depth() as f32));
            let Some(row) = rows.get(&item.id) else {
                return line;
            };
            line.child(
                h_flex()
                    .gap(px(8.))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.5))
                    .child(
                        div()
                            .w(px(12.))
                            .flex_none()
                            .when(entry.is_folder(), |slot| {
                                slot.child(Icon::new(chevron).with_size(px(12.)).text_color(muted))
                            }),
                    )
                    .child(div().flex_none().text_color(muted).child(row.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().child(row.value.clone()))
                    .child(div().flex_none().text_color(muted).child(row.kind.clone()))
                    .children(row.document.map(|ix| {
                        let this = this.clone();
                        Button::new(("open-document", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::PanelRightOpen)
                            .accessibility_label(t("Open document"))
                            .tooltip(t("Open document"))
                            .on_click(move |_, _, cx| {
                                // The row would open or close as well.
                                cx.stop_propagation();
                                this.update(cx, |_, cx| cx.emit(OpenDocument(ix)));
                            })
                    })),
            )
        })
    }
}
