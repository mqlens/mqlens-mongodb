//! Offers names, operators and values in the editors.

use gpui_kit::component::input::{CompletionProvider, Rope, RopeExt as _};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, InsertTextFormat,
    Range, TextEdit,
};
use mqlens_core::complete::{Fields, Place, suggest};
use std::cell::RefCell;
use std::rc::Rc;

/// The fields seen in a collection, shared by its editors.
pub type Known = Rc<RefCell<Fields>>;

pub struct Completion {
    pub place: Place,
    pub known: Known,
}

impl CompletionProvider for Completion {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let before = text.slice(..offset).to_string();
        // What follows only matters up to the end of the line.
        let after: String = text.slice(offset..).chars().take(200).collect();
        let found = suggest(self.place, &before, &after, &self.known.borrow());
        let range = Range::new(
            text.offset_to_position(offset - found.replaces),
            text.offset_to_position(offset),
        );
        let items = found.items.into_iter().map(|item| CompletionItem {
            label: item.label,
            detail: (!item.detail.is_empty()).then(|| item.detail.to_string()),
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: item.insert,
            })),
            ..Default::default()
        });
        Task::ready(Ok(CompletionResponse::Array(items.collect())))
    }

    fn is_completion_trigger(&self, _: usize, typed: &str, _: &mut App) -> bool {
        let ends_in_word = typed.ends_with(|c: char| c.is_alphanumeric() || "_$.".contains(c));
        ends_in_word && !typed.contains('\n')
    }
}
