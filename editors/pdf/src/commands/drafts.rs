//! Command policy only. The controller completes inline input first, then comments
//! and page content. Markup runs after a command survives those gates.

#[derive(Clone, Copy)]
pub(super) enum Intent {
    View,
    History,
    Clipboard,
    Lock,
    Accept,
    Dismiss,
    Other,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CommentAction {
    Accept,
    Cancel,
    Consume,
    Keep,
    Finish,
}

pub(super) struct Policy {
    pub comment: CommentAction,
    pub finish_content: bool,
    pub clear_selection: bool,
}

pub(super) fn policy(intent: Intent) -> Policy {
    use Intent::*;
    let comment = match intent {
        Accept => CommentAction::Accept,
        Dismiss => CommentAction::Cancel,
        Clipboard | History => CommentAction::Consume,
        View => CommentAction::Keep,
        Lock | Other => CommentAction::Finish,
    };
    Policy {
        comment,
        finish_content: matches!(intent, History | Clipboard | Other),
        clear_selection: matches!(intent, Accept | Dismiss | Clipboard | Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_changes_preserve_drafts_and_history_keeps_clean_selections() {
        let p = policy(Intent::View);
        assert_eq!(p.comment, CommentAction::Keep);
        assert!(!p.finish_content && !p.clear_selection);
        let p = policy(Intent::History);
        assert_eq!(p.comment, CommentAction::Consume);
        assert!(p.finish_content && !p.clear_selection);
        let p = policy(Intent::Clipboard);
        assert_eq!(p.comment, CommentAction::Consume);
        assert!(p.finish_content && p.clear_selection);
        let p = policy(Intent::Lock);
        assert_eq!(p.comment, CommentAction::Finish);
        assert!(!p.finish_content && !p.clear_selection);
    }

    #[test]
    fn explicit_completion_is_handled_once_and_navigation_finishes_edits() {
        for (command, expected) in [
            (Intent::Accept, CommentAction::Accept),
            (Intent::Dismiss, CommentAction::Cancel),
        ] {
            let p = policy(command);
            assert_eq!(p.comment, expected);
            assert!(!p.finish_content && p.clear_selection);
        }
        let p = policy(Intent::Other);
        assert_eq!(p.comment, CommentAction::Finish);
        assert!(p.finish_content && p.clear_selection);
    }
}
