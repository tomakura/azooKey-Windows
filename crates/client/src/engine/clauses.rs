use std::collections::HashMap;

use anyhow::{ensure, Result};
use shared::proto::{ConversionTree, TreeBranch, TreeClauseNode};

use super::ipc_service::{Candidates, TreeView};

#[derive(Clone, Debug)]
pub struct Clause {
    pub reading: String,
    pub text: String,
    pub pending: bool,
}

#[derive(Clone, Debug)]
pub struct ClauseSession {
    pub clauses: Vec<Clause>,
    pub active: usize,
    /// The engine's tree for the conversion the session started from.
    pub tree: Option<ConversionTree>,
}

/// Rebuild the tree for the clauses the composition shows, given as text and reading length.
/// A clause over the same reading as one of `base` keeps its statistics and alternatives;
/// `active` replaces that clause's branches with every selectable candidate, in order.
pub fn rebuild_tree(
    base: &ConversionTree,
    clauses: &[(String, i32)],
    active: Option<(usize, &[String])>,
) -> ConversionTree {
    let mut known = HashMap::new();
    let mut offset = 0;
    for node in &base.clauses {
        known.insert((offset, node.corresponding_count), node);
        offset += node.corresponding_count;
    }
    let mut offset = 0;
    let clauses = clauses
        .iter()
        .enumerate()
        .map(|(index, (text, count))| {
            let base = known.get(&(offset, *count)).copied();
            offset += count;
            let probability = |candidate: &str| {
                base.and_then(|node| {
                    if node.text == candidate {
                        Some(node.probability)
                    } else {
                        node.branches
                            .iter()
                            .find(|branch| branch.text == candidate)
                            .map(|branch| branch.probability)
                    }
                })
                .unwrap_or(-1)
            };
            let mut node = match base {
                Some(node) if node.text == *text => node.clone(),
                // Another choice for the same reading: the engine's choice becomes an alternative.
                Some(node) => {
                    let mut branches: Vec<TreeBranch> = std::iter::once(TreeBranch {
                        text: node.text.clone(),
                        probability: node.probability,
                    })
                    .chain(
                        node.branches
                            .iter()
                            .filter(|branch| branch.text != *text)
                            .cloned(),
                    )
                    .collect();
                    branches.sort_by_key(|branch| std::cmp::Reverse(branch.probability));
                    TreeClauseNode {
                        text: text.clone(),
                        corresponding_count: *count,
                        probability: probability(text),
                        zenzai_corrected: false,
                        high_confidence: false,
                        branches,
                    }
                }
                None => TreeClauseNode {
                    text: text.clone(),
                    corresponding_count: *count,
                    probability: -1,
                    ..TreeClauseNode::default()
                },
            };
            if let Some((_, items)) = active.filter(|(active, _)| *active == index) {
                node.branches = items
                    .iter()
                    .map(|text| TreeBranch {
                        text: text.clone(),
                        probability: probability(text),
                    })
                    .collect();
            }
            node
        })
        .collect();
    ConversionTree {
        clauses,
        predictions: base.predictions.clone(),
    }
}

/// The tree for the whole candidate at `index` of a sentence conversion, so choosing another
/// sentence moves the highlighted path through the engine's alternatives.
pub fn candidate_tree_view(candidates: &Candidates, index: usize) -> Option<TreeView> {
    let base = candidates.tree.as_ref()?;
    let tree = if index == 0 {
        base.clone()
    } else {
        let count = *candidates.corresponding_count.get(index)?;
        let mut clauses: Vec<(String, i32)> = candidates
            .clauses
            .get(index)
            .into_iter()
            .flatten()
            .map(|clause| (clause.text.clone(), clause.corresponding_count))
            .collect();
        if clauses.is_empty() {
            clauses.push((candidates.texts[index].clone(), count));
        }
        if let Some(subtext) = candidates
            .sub_texts
            .get(index)
            .filter(|subtext| !subtext.is_empty())
        {
            clauses.push((subtext.clone(), shared::grapheme_count(subtext) as i32));
        }
        rebuild_tree(base, &clauses, None)
    };
    Some(TreeView::whole(Some(tree), Some(index as i32)))
}

impl ClauseSession {
    pub fn new(candidates: &Candidates, index: usize) -> Result<Self> {
        let text = candidates
            .texts
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("Missing selected candidate"))?;
        let count = candidates.corresponding_count[index] as usize;
        let reading = shared::graphemes(&candidates.hiragana);
        ensure!(
            count > 0 && count <= reading.len(),
            "Invalid candidate reading length"
        );
        let mut clauses = Vec::new();
        let mut offset = 0;
        for clause in candidates.clauses.get(index).into_iter().flatten() {
            let end = offset + clause.corresponding_count as usize;
            ensure!(
                end > offset && end <= count,
                "Invalid clause reading length"
            );
            clauses.push(Clause {
                reading: reading[offset..end].concat(),
                text: clause.text.clone(),
                pending: false,
            });
            offset = end;
        }
        if clauses.is_empty() {
            clauses.push(Clause {
                reading: reading[..count].concat(),
                text: text.clone(),
                pending: false,
            });
        } else {
            ensure!(
                offset == count
                    && clauses
                        .iter()
                        .map(|clause| clause.text.as_str())
                        .collect::<String>()
                        == *text,
                "Clause data does not match candidate"
            );
        }
        if count < reading.len() {
            clauses.push(Clause {
                reading: reading[count..].concat(),
                text: candidates.sub_texts[index].clone(),
                pending: true,
            });
        }
        Ok(Self {
            clauses,
            active: 0,
            tree: candidates.tree.clone(),
        })
    }

    /// The tree as the composition currently shows it, focused on the active clause, whose
    /// branches are `candidates` with `selection` chosen.
    pub fn tree_view(&self, candidates: &Candidates, selection: usize) -> Option<TreeView> {
        let base = self.tree.as_ref()?;
        let clauses: Vec<(String, i32)> = self
            .clauses
            .iter()
            .map(|clause| {
                (
                    clause.text.clone(),
                    shared::grapheme_count(&clause.reading) as i32,
                )
            })
            .collect();
        Some(TreeView {
            tree: Some(rebuild_tree(
                base,
                &clauses,
                Some((self.active, &candidates.texts)),
            )),
            active_clause: Some(self.active as i32),
            active_branch: Some(selection as i32),
        })
    }

    pub fn move_target(&mut self, offset: i32) {
        self.active =
            (self.active as i32 + offset).clamp(0, self.clauses.len() as i32 - 1) as usize;
    }

    pub fn resize(&mut self, offset: i32) -> bool {
        if offset < 0 {
            let active_reading = self.clauses[self.active].reading.clone();
            let clusters = shared::graphemes(&active_reading);
            if clusters.len() <= 1 {
                return false;
            }
            let moved = clusters[clusters.len() - 1].to_string();
            self.clauses[self.active].reading = clusters[..clusters.len() - 1].concat();
            if self.active + 1 == self.clauses.len() {
                self.clauses.push(Clause {
                    reading: String::new(),
                    text: String::new(),
                    pending: true,
                });
            }
            self.clauses[self.active + 1].reading.insert_str(0, &moved);
        } else {
            if self.active + 1 == self.clauses.len() {
                return false;
            }
            let next_reading = self.clauses[self.active + 1].reading.clone();
            let clusters = shared::graphemes(&next_reading);
            let moved = clusters[0];
            self.clauses[self.active].reading.push_str(moved);
            let remaining = clusters[1..].concat();
            if remaining.is_empty() {
                self.clauses.remove(self.active + 1);
            } else {
                self.clauses[self.active + 1].reading = remaining;
            }
        }
        true
    }

    pub fn display(&self) -> (String, String, String) {
        (
            self.clauses[..self.active]
                .iter()
                .map(|clause| clause.text.as_str())
                .collect(),
            self.clauses[self.active].text.clone(),
            self.clauses[self.active + 1..]
                .iter()
                .map(|clause| clause.text.as_str())
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::proto::ConversionClause;

    fn node(text: &str, count: i32, probability: i32, branches: &[(&str, i32)]) -> TreeClauseNode {
        TreeClauseNode {
            text: text.into(),
            corresponding_count: count,
            probability,
            zenzai_corrected: text == "晴れ",
            high_confidence: false,
            branches: branches
                .iter()
                .map(|(text, probability)| TreeBranch {
                    text: (*text).into(),
                    probability: *probability,
                })
                .collect(),
        }
    }

    fn clause(text: &str, count: i32) -> ConversionClause {
        ConversionClause {
            text: text.into(),
            corresponding_count: count,
        }
    }

    fn candidates() -> Candidates {
        Candidates {
            texts: vec!["今日は晴れ".into(), "今日は腫れ".into()],
            sub_texts: vec!["ですね".into(), "ですね".into()],
            hiragana: "きょうははれですね".into(),
            corresponding_count: vec![6, 6],
            is_prediction: vec![false, false],
            clauses: vec![
                vec![clause("今日は", 4), clause("晴れ", 2)],
                vec![clause("今日は", 4), clause("腫れ", 2)],
            ],
            tree: Some(ConversionTree {
                clauses: vec![
                    node("今日は", 4, 94, &[("京は", 5)]),
                    node("晴れ", 2, 27, &[("腫れ", 73)]),
                    node("ですね", 3, -1, &[]),
                ],
                predictions: vec!["今日は晴れですね".into()],
            }),
            ..Candidates::default()
        }
    }

    fn sentence() -> ClauseSession {
        ClauseSession::new(&candidates(), 0).unwrap()
    }

    fn texts(tree: &ConversionTree) -> Vec<&str> {
        tree.clauses.iter().map(|node| node.text.as_str()).collect()
    }

    #[test]
    fn tree_follows_clause_moves_selection_and_resizing() {
        let mut session = sentence();
        session.move_target(1);
        let clause_candidates = Candidates {
            texts: vec!["晴れ".into(), "腫れ".into(), "張れ".into()],
            ..Candidates::default()
        };
        session.clauses[1].text = "腫れ".into();
        let view = session.tree_view(&clause_candidates, 1).unwrap();
        assert_eq!(view.active_clause, Some(1));
        assert_eq!(view.active_branch, Some(1));
        let tree = view.tree.unwrap();
        assert_eq!(texts(&tree), ["今日は", "腫れ", "ですね"]);
        // The untouched clause keeps the engine's statistics; the chosen one shows its share.
        assert_eq!(tree.clauses[0].probability, 94);
        assert_eq!(tree.clauses[1].probability, 73);
        assert!(!tree.clauses[1].zenzai_corrected);
        // The active clause lists every selectable candidate in order.
        assert_eq!(
            tree.clauses[1]
                .branches
                .iter()
                .map(|branch| (branch.text.as_str(), branch.probability))
                .collect::<Vec<_>>(),
            [("晴れ", 27), ("腫れ", 73), ("張れ", -1)]
        );
        assert_eq!(tree.predictions, ["今日は晴れですね"]);
        // Shortening the first clause changes both readings, so neither keeps statistics.
        session.active = 0;
        assert!(session.resize(-1));
        session.clauses[0].text = "今日".into();
        session.clauses[1].text = "は晴れ".into();
        let tree = session
            .tree_view(&Candidates::default(), 0)
            .unwrap()
            .tree
            .unwrap();
        assert_eq!(texts(&tree), ["今日", "は晴れ", "ですね"]);
        assert_eq!(
            tree.clauses
                .iter()
                .map(|node| node.corresponding_count)
                .collect::<Vec<_>>(),
            [3, 3, 3]
        );
        assert!(tree.clauses[..2].iter().all(|node| node.probability == -1));
        // Without a tree from the engine, the list is shown as before.
        session.tree = None;
        assert!(session.tree_view(&Candidates::default(), 0).is_none());
    }

    #[test]
    fn choosing_another_sentence_moves_the_highlighted_path() {
        let candidates = candidates();
        let first = candidate_tree_view(&candidates, 0).unwrap();
        assert_eq!(first.tree, candidates.tree);
        assert_eq!(first.active_clause, Some(-1));
        assert_eq!(first.active_branch, Some(0));
        let second = candidate_tree_view(&candidates, 1).unwrap();
        let tree = second.tree.unwrap();
        assert_eq!(second.active_branch, Some(1));
        assert_eq!(texts(&tree), ["今日は", "腫れ", "ですね"]);
        assert_eq!(tree.clauses[1].probability, 73);
        assert_eq!(tree.clauses[1].branches[0].text, "晴れ");
        assert!(candidate_tree_view(&Candidates::default(), 0).is_none());
    }

    #[test]
    fn inactive_clause_branches_stay_sorted_by_probability_and_empty_subtext_adds_no_clause() {
        let base = ConversionTree {
            clauses: vec![node(
                "A",
                2,
                8,
                &[("B", 40), ("C", 25), ("D", 15), ("E", 12)],
            )],
            predictions: vec![],
        };
        let rebuilt = rebuild_tree(&base, &[("E".into(), 2)], None);
        assert_eq!(
            rebuilt.clauses[0]
                .branches
                .iter()
                .map(|branch| (branch.text.as_str(), branch.probability))
                .collect::<Vec<_>>(),
            [("B", 40), ("C", 25), ("D", 15), ("A", 8)]
        );
        // A multi-scalar grapheme like 👩‍💻 has corresponding_count 1 in Swift and empty subtext.
        let emoji = Candidates {
            texts: vec!["技術者".into(), "👩‍💻".into()],
            sub_texts: vec![String::new(), String::new()],
            hiragana: "👩‍💻".into(),
            corresponding_count: vec![1, 1],
            is_prediction: vec![false, false],
            clauses: vec![vec![], vec![]],
            tree: Some(ConversionTree {
                clauses: vec![node("技術者", 1, 80, &[("👩‍💻", 20)])],
                predictions: vec![],
            }),
            ..Candidates::default()
        };
        let view = candidate_tree_view(&emoji, 1).unwrap().tree.unwrap();
        assert_eq!(texts(&view), ["👩‍💻"]);

        // ClauseSession also treats multi-scalar graphemes as one unit without splitting them.
        let mut exact_session = ClauseSession::new(&emoji, 0).unwrap();
        assert_eq!(exact_session.clauses.len(), 1);
        assert_eq!(exact_session.clauses[0].reading, "👩‍💻");
        assert!(!exact_session.clauses[0].pending);
        assert!(!exact_session.resize(-1));
        let exact_tree = exact_session.tree_view(&emoji, 0).unwrap().tree.unwrap();
        assert_eq!(exact_tree.clauses.len(), 1);
        assert_eq!(exact_tree.clauses[0].corresponding_count, 1);

        // Partial conversion with a multi-scalar grapheme in the unconverted tail keeps unit alignment.
        let partial_emoji = Candidates {
            texts: vec!["今日".into(), "京".into()],
            sub_texts: vec!["👩‍💻".into(), "👩‍💻".into()],
            hiragana: "きょう👩‍💻".into(),
            corresponding_count: vec![3, 3],
            is_prediction: vec![false, false],
            clauses: vec![vec![clause("今日", 3)], vec![clause("京", 3)]],
            tree: Some(ConversionTree {
                clauses: vec![node("今日", 3, 90, &[("京", 10)]), node("👩‍💻", 1, -1, &[])],
                predictions: vec![],
            }),
            ..Candidates::default()
        };
        let second_view = candidate_tree_view(&partial_emoji, 1)
            .unwrap()
            .tree
            .unwrap();
        assert_eq!(texts(&second_view), ["京", "👩‍💻"]);
        assert_eq!(
            second_view
                .clauses
                .iter()
                .map(|clause| clause.corresponding_count)
                .collect::<Vec<_>>(),
            [3, 1]
        );
        let mut partial_session = ClauseSession::new(&partial_emoji, 0).unwrap();
        assert_eq!(partial_session.clauses.len(), 2);
        assert_eq!(partial_session.clauses[0].reading, "きょう");
        assert_eq!(partial_session.clauses[1].reading, "👩‍💻");
        assert!(partial_session.clauses[1].pending);
        assert!(partial_session.resize(1));
        assert_eq!(partial_session.clauses.len(), 1);
        assert_eq!(partial_session.clauses[0].reading, "きょう👩‍💻");
        assert!(partial_session.resize(-1));
        assert_eq!(partial_session.clauses.len(), 2);
        assert_eq!(partial_session.clauses[0].reading, "きょう");
        assert_eq!(partial_session.clauses[1].reading, "👩‍💻");
        let partial_tree = partial_session
            .tree_view(&partial_emoji, 0)
            .unwrap()
            .tree
            .unwrap();
        assert_eq!(
            partial_tree
                .clauses
                .iter()
                .map(|clause| clause.corresponding_count)
                .collect::<Vec<_>>(),
            [3, 1]
        );
    }

    #[test]
    fn moving_between_clauses_keeps_all_uncommitted_text() {
        let mut session = sentence();
        for offset in [1, 1, 1, -1, -1, -1] {
            session.move_target(offset);
            let (before, active, after) = session.display();
            assert_eq!(format!("{before}{active}{after}"), "今日は晴れですね");
            assert_eq!(
                session
                    .clauses
                    .iter()
                    .map(|clause| clause.reading.as_str())
                    .collect::<String>(),
                "きょうははれですね"
            );
        }
        assert_eq!(session.active, 0);
    }

    #[test]
    fn resizing_preserves_reading_and_handles_unicode_and_boundaries() {
        let mut session = sentence();
        assert!(session.resize(-1));
        assert_eq!(session.clauses[0].reading, "きょう");
        assert_eq!(session.clauses[1].reading, "ははれ");
        assert!(session.resize(1));
        assert_eq!(session.clauses[0].reading, "きょうは");
        session.active = 2;
        assert!(!session.resize(1));
        session.clauses[2].reading = "𠮷あ".into();
        assert!(session.resize(-1));
        assert_eq!(session.clauses[2].reading, "𠮷");
        assert!(!session.resize(-1));
        assert!(session.resize(1));
        assert_eq!(session.clauses[2].reading, "𠮷あ");
    }
}
