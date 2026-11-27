//! Payloads for [`BlockEditorEvent`](super::BlockEditorEvent).

use super::{id::BlockId, position::BlockPosition, selection::BlockSelection};

/// What one committed edit group changed and how the selection moved.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSummary {
    /// Blocks touched by the transaction, in first-seen order. Removed blocks
    /// are included from the recorded inverse steps.
    pub affected: Vec<BlockId>,
    pub selection_before: BlockSelection,
    pub selection_after: BlockSelection,
}

/// The selection after a caret or selection change.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionSummary {
    pub selection: BlockSelection,
    /// The caret (selection head) when the selection is a text selection.
    pub caret: Option<BlockPosition>,
}

impl SelectionSummary {
    pub(crate) fn new(selection: BlockSelection) -> Self {
        let caret = match &selection {
            BlockSelection::Text { head, .. } => Some(*head),
            BlockSelection::Blocks { .. } | BlockSelection::Cells { .. } => None,
        };
        Self { selection, caret }
    }
}
