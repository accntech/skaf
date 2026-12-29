use super::Kind;
use anyhow::{Context as _, Result, ensure};
use skaf_pdf_engine::{Edit, FormField, NewField};
use std::collections::BTreeSet;

pub(super) struct Suggestion<'a> {
    pub(super) index: usize,
    pub(super) name: &'a str,
    pub(super) kind: Kind,
    pub(super) options: Vec<&'a str>,
}

// A radio group can span several AddField edits, interleaved with other fields in page order.
pub(super) fn suggestion_rows(edits: &[Edit]) -> Vec<Suggestion<'_>> {
    let mut rows: Vec<Suggestion<'_>> = Vec::new();
    let mut groups = std::collections::HashMap::new();
    for (index, edit) in edits.iter().enumerate() {
        let Edit::AddField {
            name: Some(name),
            kind,
            ..
        } = edit
        else {
            continue;
        };
        let mut options = Vec::new();
        let kind = match kind {
            NewField::Radio { export, .. } => {
                let row = *groups.entry(name).or_insert(rows.len());
                if let Some(existing) = rows.get_mut(row) {
                    existing.options.push(export);
                    continue;
                }
                options.push(export.as_str());
                Kind::Radio
            }
            NewField::Signature => Kind::Signature,
            NewField::CheckBox => Kind::Check,
            NewField::Comb { .. } => Kind::Comb,
            NewField::Date => Kind::Date,
            NewField::Combo { .. } => Kind::Dropdown,
            NewField::List { .. } => Kind::List,
            _ => Kind::Text,
        };
        rows.push(Suggestion {
            index,
            name,
            kind,
            options,
        });
    }
    rows
}

pub(super) fn normalize_detected(edits: &mut [Edit]) {
    // Keep the detector's geometry and appearance. A plain printed
    // Date gets the same editable date type as a hand-placed field.
    for edit in edits {
        if let Edit::AddField {
            name: Some(name),
            kind,
            ..
        } = edit
            && name.eq_ignore_ascii_case("date")
            && matches!(kind, NewField::Text { multiline: false })
        {
            *kind = NewField::Date;
        }
    }
}

fn conflicting_names(a: &str, b: &str) -> bool {
    let parent = |a: &str, b: &str| b.strip_prefix(a).is_some_and(|rest| rest.starts_with('.'));
    a == b || parent(a, b) || parent(b, a)
}

pub(super) fn accepted_batch(suggestions: &[Edit], excluded: &BTreeSet<String>) -> Option<Edit> {
    let edits: Vec<_> = suggestions
        .iter()
        .filter(|edit| match edit {
            Edit::AddField {
                name: Some(name), ..
            }
            | Edit::SetFieldProps { name, .. } => !excluded.contains(name),
            _ => true,
        })
        .cloned()
        .collect();
    (!edits.is_empty()).then(|| Edit::Batch {
        label: "Detect form fields".into(),
        edits,
    })
}

pub(super) fn revise(
    edits: &mut [Edit],
    excluded: &mut BTreeSet<String>,
    fields: &[FormField],
    index: usize,
    value: &str,
    kind: Kind,
) -> Result<Option<String>> {
    let row = suggestion_rows(edits)
        .into_iter()
        .find(|r| r.index == index)
        .context("This suggestion is no longer available.")?;
    let split = row.options.len() > 1 && kind != row.kind;
    ensure!(
        !split || kind == Kind::Check,
        "Split this group into checkboxes before changing individual types."
    );
    let change_type = kind != row.kind;
    let old = row.name.to_owned();
    if old != value {
        rename(edits, excluded, fields, &old, value)?;
    }
    if split {
        Ok(split_radio_group(edits, excluded, fields, value))
    } else {
        // Preserve detector-specific settings whenever the type stays the same.
        if change_type && let Edit::AddField { kind: field, .. } = &mut edits[index] {
            *field = kind.field(None);
        }
        Ok(Some(value.into()))
    }
}

fn rename(
    edits: &mut [Edit],
    excluded: &mut BTreeSet<String>,
    fields: &[FormField],
    old: &str,
    value: &str,
) -> Result<()> {
    ensure!(
        value.split('.').all(|part| !part.trim().is_empty()),
        "Enter a name without empty sections."
    );
    let conflicts = |other: &str| conflicting_names(value, other);
    ensure!(
        !fields.iter().any(|f| conflicts(&f.name))
            && !edits.iter().any(
                |e| matches!(e, Edit::AddField { name: Some(n), .. } if n != old && conflicts(n))
            ),
        "Choose a name that isn’t already in use."
    );
    for edit in edits {
        match edit {
            Edit::AddField {
                name: Some(name),
                kind,
                ..
            } if name == old => {
                *name = value.into();
                if let NewField::Radio { group, .. } = kind {
                    *group = Some(value.into());
                }
            }
            Edit::SetFieldProps { name, .. } if name == old => *name = value.into(),
            _ => {}
        }
    }
    if excluded.remove(old) {
        excluded.insert(value.into());
    }
    Ok(())
}

fn split_radio_group(
    edits: &mut [Edit],
    excluded: &mut BTreeSet<String>,
    fields: &[FormField],
    group: &str,
) -> Option<String> {
    let mut taken: Vec<_> = fields
        .iter()
        .map(|f| f.name.clone())
        .chain(
            suggestion_rows(edits)
                .into_iter()
                .map(|r| r.name.to_owned()),
        )
        .collect();
    let skipped = excluded.remove(group);
    let mut previous = None;
    let mut selected = None;
    // Detection emits each widget followed by its appearance and page rotation.
    for edit in edits {
        match edit {
            Edit::AddField {
                name: Some(name),
                kind,
                ..
            } if name == group => {
                let NewField::Radio { export, .. } = kind else {
                    continue;
                };
                let base = format!("{group} {export}").replace('.', " ");
                let next = taken.len() + 1;
                let unique = (1..next)
                    .map(|i| {
                        if i == 1 {
                            base.clone()
                        } else {
                            format!("{base} {i}")
                        }
                    })
                    .find(|candidate| !taken.iter().any(|n| conflicting_names(candidate, n)))
                    .unwrap_or_else(|| {
                        if next == 1 {
                            base
                        } else {
                            format!("{base} {next}")
                        }
                    });
                taken.push(unique.clone());
                if skipped {
                    excluded.insert(unique.clone());
                }
                selected.get_or_insert_with(|| unique.clone());
                *name = unique.clone();
                *kind = NewField::CheckBox;
                previous = Some(unique);
            }
            Edit::SetFieldProps { name, props } if name == group => {
                if let Some(next) = previous.take() {
                    *name = next;
                    if let Some((i, _)) = &mut props.rotation {
                        *i = 0;
                    }
                    if let Some((i, _)) = &mut props.rect {
                        *i = 0;
                    }
                }
            }
            _ => {}
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_a_renamed_radio_group_preserves_exclusions_and_rejects_invalid_changes() {
        let mut edits = ["Yes", "No"].map(|value| Edit::AddField {
            page: 0,
            rect: [0., 0., 16., 16.],
            name: Some("Approve".into()),
            kind: NewField::Radio {
                group: None,
                export: value.into(),
            },
        });
        let mut excluded = BTreeSet::from(["Approve".to_owned()]);
        assert_eq!(suggestion_rows(&edits)[0].options, ["Yes", "No"]);
        assert!(revise(&mut edits, &mut excluded, &[], 0, "Renamed", Kind::Text).is_err());
        assert_eq!(suggestion_rows(&edits)[0].name, "Approve");
        let first = revise(&mut edits, &mut excluded, &[], 0, "Answer", Kind::Check).unwrap();
        assert_eq!(first.as_deref(), Some("Answer Yes"));
        assert_eq!(
            excluded,
            BTreeSet::from(["Answer Yes".into(), "Answer No".into()])
        );
        assert!(accepted_batch(&edits, &excluded).is_none());
        assert!(revise(&mut edits, &mut excluded, &[], 0, "Answer No", Kind::Check).is_err());
    }

    #[test]
    fn exclusions_remove_the_widget_and_its_properties() {
        let mut edits = ["DATE", "Name"]
            .into_iter()
            .flat_map(|name| {
                [
                    Edit::AddField {
                        page: 2,
                        rect: [0., 0., 40., 10.],
                        name: Some(name.into()),
                        kind: NewField::Text { multiline: false },
                    },
                    Edit::SetFieldProps {
                        name: name.into(),
                        props: Default::default(),
                    },
                ]
            })
            .collect::<Vec<_>>();
        normalize_detected(&mut edits);
        let Some(Edit::Batch {
            edits: accepted, ..
        }) = accepted_batch(&edits, &BTreeSet::from(["Name".into()]))
        else {
            panic!("expected an accepted batch")
        };
        assert!(
            matches!(accepted.as_slice(), [Edit::AddField { kind: NewField::Date, .. }, Edit::SetFieldProps { name, .. }] if name == "DATE")
        );
        assert!(accepted_batch(&edits, &BTreeSet::from(["DATE".into(), "Name".into()])).is_none());
    }

    #[test]
    fn detector_preserves_multiline_fields_and_rejects_hierarchy_conflicts() {
        let mut edits = ["Date", "Person.Name"].map(|name| Edit::AddField {
            page: 0,
            rect: [0., 0., 70., 20.],
            name: Some(name.into()),
            kind: NewField::Text { multiline: true },
        });
        normalize_detected(&mut edits);
        let mut excluded = BTreeSet::new();
        for name in ["Person", "Person.Name.Given", "Person..Name"] {
            assert!(revise(&mut edits, &mut excluded, &[], 0, name, Kind::Text).is_err());
        }
        assert!(revise(&mut edits, &mut excluded, &[], 7, "Missing", Kind::Text).is_err());
        revise(&mut edits, &mut excluded, &[], 0, "Person.DOB", Kind::Text).unwrap();
        assert!(
            matches!(&edits[0],Edit::AddField{name:Some(name),kind:NewField::Text { multiline:true },..} if name=="Person.DOB")
        );
    }
}
