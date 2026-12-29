//! Group and navigate spelling and grammar results for a single document revision.
use crate::actions::WordId;
use skaf_docs::{
    doc::Document as WordDocument,
    proofing::{ProofIssueId, ProofKey, ProofKind, ProofReport},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProofFilter {
    #[default]
    All,
    Spelling,
    Grammar,
}

impl ProofFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Spelling, Self::Grammar];

    pub fn matches(self, kind: ProofKind) -> bool {
        match self {
            Self::All => true,
            Self::Spelling => kind == ProofKind::Spelling,
            Self::Grammar => kind == ProofKind::Grammar,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Spelling => "Spelling",
            Self::Grammar => "Grammar",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Spelling => 1,
            Self::Grammar => 2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub tab: WordId,
    pub key: ProofKey,
    pub sequence: u64,
}

pub struct DisplayReport {
    pub request: Request,
    pub issues: Vec<ProofIssueId>,
    pub more: bool,
    pub spelling_count: usize,
    pub grammar_count: usize,
    pub groups: Vec<IssueGroup>,
    group_by_issue: Vec<(usize, usize)>,
}

pub struct IssueGroup {
    pub kind: ProofKind,
    pub label: String,
    pub indices: Vec<usize>,
}

impl DisplayReport {
    pub fn new(request: Request, report: ProofReport, doc: &WordDocument) -> Self {
        let mut groups: Vec<IssueGroup> = Vec::new();
        let mut spelling = std::collections::HashMap::new();
        let mut group_by_issue = Vec::new();
        let mut spelling_count = 0;
        let mut grammar_count = 0;
        for (index, issue) in report.issues.iter().enumerate() {
            match issue.kind {
                ProofKind::Spelling => spelling_count += 1,
                ProofKind::Grammar => grammar_count += 1,
            }
            let text = doc
                .para(request.key.story, &issue.path)
                .and_then(|para| para.text.get(issue.start..issue.end))
                .unwrap_or_default();
            let group_index = if issue.kind == ProofKind::Spelling && !text.is_empty() {
                *spelling.entry(text.to_owned()).or_insert(groups.len())
            } else {
                groups.len()
            };
            if group_index == groups.len() {
                let label = if text.trim().is_empty() {
                    if text.len() > 1 && text.chars().all(|ch| ch == ' ') {
                        "Extra space".into()
                    } else {
                        "Whitespace".into()
                    }
                } else {
                    text.chars().take(72).collect()
                };
                groups.push(IssueGroup {
                    kind: issue.kind,
                    label,
                    indices: Vec::new(),
                });
            }
            let group = &mut groups[group_index];
            group_by_issue.push((group_index, group.indices.len()));
            group.indices.push(index);
        }
        Self {
            request,
            issues: report.issues,
            more: report.more,
            spelling_count,
            grammar_count,
            groups,
            group_by_issue,
        }
    }

    pub fn count_for(&self, filter: ProofFilter) -> usize {
        match filter {
            ProofFilter::All => self.issues.len(),
            ProofFilter::Spelling => self.spelling_count,
            ProofFilter::Grammar => self.grammar_count,
        }
    }

    pub fn visible_groups(&self, filter: ProofFilter) -> Vec<usize> {
        self.groups
            .iter()
            .enumerate()
            .filter(|(_, group)| filter.matches(group.kind))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn first_for(&self, filter: ProofFilter) -> Option<usize> {
        if self.more {
            self.issues
                .iter()
                .position(|issue| filter.matches(issue.kind))
        } else {
            self.groups
                .iter()
                .find(|group| filter.matches(group.kind))
                .and_then(|group| group.indices.first().copied())
        }
    }

    pub fn adjacent(&self, index: usize, next: bool, filter: ProofFilter) -> Option<usize> {
        self.issues.get(index)?;
        // A capped report must end at the last source occurrence so F7 can
        // continue past the report boundary without skipping any findings.
        if self.more {
            return if next {
                ((index + 1)..self.issues.len())
                    .find(|&candidate| filter.matches(self.issues[candidate].kind))
            } else {
                (0..index)
                    .rev()
                    .find(|&candidate| filter.matches(self.issues[candidate].kind))
            };
        }
        let &(group, offset) = self.group_by_issue.get(index)?;
        if !filter.matches(self.groups[group].kind) {
            return self.first_for(filter);
        }
        let indices = &self.groups[group].indices;
        if next {
            indices.get(offset + 1).copied().or_else(|| {
                self.groups[group + 1..]
                    .iter()
                    .find(|candidate| filter.matches(candidate.kind))
                    .and_then(|candidate| candidate.indices.first().copied())
            })
        } else if let Some(previous) = offset.checked_sub(1) {
            indices.get(previous).copied()
        } else {
            self.groups[..group]
                .iter()
                .rev()
                .find(|candidate| filter.matches(candidate.kind))
                .and_then(|candidate| candidate.indices.last().copied())
        }
    }

    pub fn resume_index(
        &self,
        previous: &Self,
        selected: usize,
        filter: ProofFilter,
    ) -> Option<usize> {
        previous.issues.get(selected)?;
        let mut candidate = Some(selected);
        while let Some(index) = candidate {
            if let Some(found) = self
                .issues
                .iter()
                .position(|id| *id == previous.issues[index] && filter.matches(id.kind))
            {
                return Some(found);
            }
            candidate = previous.adjacent(index, true, filter);
        }
        self.first_for(filter)
    }

    pub fn visible_row(&self, index: usize, filter: ProofFilter) -> Option<usize> {
        let &(group, _) = self.group_by_issue.get(index)?;
        self.groups
            .iter()
            .enumerate()
            .filter(|(_, item)| filter.matches(item.kind))
            .position(|(candidate, _)| candidate == group)
    }

    pub fn occurrence(&self, issue_index: usize) -> Option<String> {
        let &(group, offset) = self.group_by_issue.get(issue_index)?;
        let count = self.groups[group].indices.len();
        (count > 1).then(|| {
            if self.more {
                format!("{} · {count} listed", offset + 1)
            } else {
                format!("{} of {count}", offset + 1)
            }
        })
    }

    pub fn group_count(&self, issue_index: usize) -> usize {
        self.group_by_issue
            .get(issue_index)
            .map_or(1, |&(group, _)| self.groups[group].indices.len())
    }
}
