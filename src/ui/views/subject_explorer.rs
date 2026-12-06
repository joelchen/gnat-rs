//! Hierarchical Subject Explorer tree view (`SubjectExplorer` in `subject_explorer.go`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crossterm::event::{KeyCode, KeyEvent};
use galaxy_tui_core::{KeyHint, ParsedTheme, TableNavState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Cell, Row, Table};

use crate::eval::{format_bytes, format_json_pretty, format_number};
use crate::nats::{RawMessage, StreamInfo};
use crate::ui::preview::{MasterDetailLayout, ScrollTextView};

/// Removes trailing NATS wildcards (`.>`, `.*`, `>`, `*`) from a subject pattern
/// (ported from `stripWildcard` in `subject_explorer.go`).
pub fn strip_wildcard(pattern: &str) -> &str {
    let s = pattern
        .strip_suffix(".>")
        .or_else(|| pattern.strip_suffix(".*"))
        .unwrap_or(pattern);
    if s == ">" || s == "*" { "" } else { s }
}

#[derive(Debug, Clone)]
pub struct SubjectInputInfo {
    pub count: u64,
    pub streams: Vec<String>,
    pub nav_subject: String,
}

#[derive(Debug, Clone)]
pub struct SubjectTreeNode {
    pub id: String,
    pub label: String,
    pub full_path: String,
    pub nav_subject: String,
    pub count: u64,
    pub streams: Vec<String>,
    pub expanded: bool,
    pub children: Vec<SubjectTreeNode>,
}

impl SubjectTreeNode {
    pub fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }
}

#[derive(Default)]
struct TrieNode {
    children: BTreeMap<String, TrieNode>,
    count: u64,
    streams: BTreeSet<String>,
    nav_subject: String,
}

/// Builds a hierarchical [`SubjectTreeNode`] tree from a subject -> [`SubjectInputInfo`] map
/// (ported from `buildSubjectTree` in `subject_explorer.go`).
pub fn build_subject_tree(subjects: &HashMap<String, SubjectInputInfo>) -> SubjectTreeNode {
    let mut root = TrieNode::default();

    for (subj, info) in subjects {
        let mut current = &mut root;
        for part in subj.split('.') {
            current = current.children.entry(part.to_string()).or_default();
        }
        current.count += info.count;
        if !info.nav_subject.is_empty() {
            current.nav_subject = info.nav_subject.clone();
        }
        for s in &info.streams {
            current.streams.insert(s.clone());
        }
    }

    aggregate_counts(&mut root);

    let mut tree_root = SubjectTreeNode {
        id: ">".to_string(),
        label: format!("> ({})", format_number(root.count)),
        full_path: ">".to_string(),
        nav_subject: String::new(),
        count: root.count,
        streams: root.streams.iter().cloned().collect(),
        expanded: true,
        children: Vec::new(),
    };

    add_trie_children(&mut tree_root, &root, "", 1);
    tree_root
}

fn aggregate_counts(node: &mut TrieNode) -> u64 {
    let mut total = node.count;
    let mut child_streams = BTreeSet::new();
    for child in node.children.values_mut() {
        total += aggregate_counts(child);
        for s in &child.streams {
            child_streams.insert(s.clone());
        }
    }
    node.streams.extend(child_streams);
    node.count = total;
    total
}

fn add_trie_children(
    parent: &mut SubjectTreeNode,
    trie_parent: &TrieNode,
    prefix: &str,
    depth: usize,
) {
    for (name, child) in &trie_parent.children {
        let full_path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let label = format!("{name} ({})", format_number(child.count));
        let mut tree_node = SubjectTreeNode {
            id: full_path.clone(),
            label,
            full_path: full_path.clone(),
            nav_subject: child.nav_subject.clone(),
            count: child.count,
            streams: child.streams.iter().cloned().collect(),
            expanded: depth < 2,
            children: Vec::new(),
        };
        if !child.children.is_empty() {
            add_trie_children(&mut tree_node, child, &full_path, depth + 1);
        }
        parent.children.push(tree_node);
    }
}

#[derive(Debug, Clone)]
pub struct FlatTreeRow {
    pub depth: usize,
    pub full_path: String,
    pub nav_subject: String,
    pub label: String,
    pub is_leaf: bool,
    pub expanded: bool,
    pub count: u64,
    pub streams: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubjectExplorerEvent {
    MonitorSubject(String),
    StreamDetail(String),
    ActivateFilter,
    Refresh,
}

/// Hierarchical tree explorer of all subjects across streams (`SubjectExplorer` in `subject_explorer.go`).
#[derive(Debug, Clone)]
pub struct SubjectExplorerView {
    pub root: Option<SubjectTreeNode>,
    pub visible_rows: Vec<FlatTreeRow>,
    pub filter: String,
    pub preview_messages: Vec<RawMessage>,
    pub nav: TableNavState,
    pub layout: MasterDetailLayout,
    pub preview: ScrollTextView,
}

impl Default for SubjectExplorerView {
    fn default() -> Self {
        Self::new()
    }
}

impl SubjectExplorerView {
    pub fn new() -> Self {
        Self {
            root: None,
            visible_rows: Vec::new(),
            filter: String::new(),
            preview_messages: Vec::new(),
            nav: TableNavState::new(0),
            layout: MasterDetailLayout::new(50),
            preview: ScrollTextView::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        "Subject Explorer"
    }

    pub fn hints(&self) -> Vec<KeyHint> {
        vec![
            KeyHint::new("Enter", "Monitor subject"),
            KeyHint::new("v", "Stream detail"),
            KeyHint::new("o/O", "Expand / Expand all"),
            KeyHint::new("C", "Collapse all"),
            KeyHint::new("/", "Filter"),
            KeyHint::new("r", "Refresh"),
            KeyHint::new("p", "Toggle preview"),
            KeyHint::new("Esc", "Back"),
        ]
    }

    pub fn populate_from_streams(
        &mut self,
        streams: &[StreamInfo],
        per_stream_subjects: &HashMap<String, HashMap<String, u64>>,
    ) {
        let mut all_subjects: HashMap<String, SubjectInputInfo> = HashMap::new();

        for stream in streams {
            if let Some(subjs) = per_stream_subjects.get(&stream.config.name)
                && !subjs.is_empty()
            {
                for (subj, &count) in subjs {
                    let entry =
                        all_subjects
                            .entry(subj.clone())
                            .or_insert_with(|| SubjectInputInfo {
                                count: 0,
                                streams: Vec::new(),
                                nav_subject: String::new(),
                            });
                    entry.count += count;
                    entry.streams.push(stream.config.name.clone());
                }
                continue;
            }

            for pattern in &stream.config.subjects {
                let display = strip_wildcard(pattern);
                if display.is_empty() {
                    continue;
                }
                let entry =
                    all_subjects
                        .entry(display.to_string())
                        .or_insert_with(|| SubjectInputInfo {
                            count: 0,
                            streams: Vec::new(),
                            nav_subject: pattern.clone(),
                        });
                entry.count += stream.state.msgs;
                entry.streams.push(stream.config.name.clone());
            }
        }

        self.root = Some(build_subject_tree(&all_subjects));
        self.rebuild_visible();
        self.update_preview();
    }

    pub fn set_filter(&mut self, query: &str) {
        self.filter = query.to_string();
        self.rebuild_visible();
        self.update_preview();
    }

    fn rebuild_visible(&mut self) {
        let mut rows = Vec::new();
        if let Some(ref root) = self.root {
            flatten_node(root, 0, &self.filter.to_lowercase(), &mut rows);
        }
        self.visible_rows = rows;
        self.nav.set_len(self.visible_rows.len());
    }

    pub fn selected_row(&self) -> Option<&FlatTreeRow> {
        self.visible_rows.get(self.nav.selected)
    }

    pub fn update_preview(&mut self) {
        let Some(row) = self.selected_row() else {
            self.preview.set_text("");
            return;
        };
        let mut b = format!(
            "Subject:  {}\n\
             Messages: {}\n",
            row.full_path,
            format_number(row.count),
        );
        if !row.streams.is_empty() {
            b.push_str("\nStreams:\n");
            for s in &row.streams {
                b.push_str(&format!("  {s}\n"));
            }
        }
        if !self.preview_messages.is_empty() {
            b.push_str("\nRecent Messages:\n");
            for msg in &self.preview_messages {
                let ts = msg.time.format("%H:%M:%S");
                b.push_str(&format!(
                    "\n  {} seq={}  {}  {}\n",
                    msg.subject,
                    msg.sequence,
                    ts,
                    format_bytes(msg.data.len() as u64)
                ));
                let mut payload = format_json_pretty(&String::from_utf8_lossy(&msg.data));
                if payload.len() > 500 {
                    payload.truncate(500);
                    payload.push_str("...");
                }
                b.push_str(&format!("    {payload}\n"));
            }
        }
        self.preview.set_text(b);
        self.preview.scroll_to(0, 0);
    }

    pub fn handle_key(&mut self, event: KeyEvent) -> Option<SubjectExplorerEvent> {
        match event.code {
            KeyCode::Enter => {
                if let Some(row) = self.selected_row() {
                    let subj = if !row.nav_subject.is_empty() {
                        row.nav_subject.clone()
                    } else if !row.is_leaf && row.full_path != ">" {
                        format!("{}.>", row.full_path)
                    } else {
                        row.full_path.clone()
                    };
                    return Some(SubjectExplorerEvent::MonitorSubject(subj));
                }
                return None;
            }
            KeyCode::Char('v') => {
                if let Some(row) = self.selected_row()
                    && let Some(first_stream) = row.streams.first()
                {
                    return Some(SubjectExplorerEvent::StreamDetail(first_stream.clone()));
                }
                return None;
            }
            KeyCode::Char('o') => {
                if let Some(path) = self.selected_row().map(|r| r.full_path.clone())
                    && let Some(ref mut root) = self.root
                {
                    toggle_expand(root, &path);
                    self.rebuild_visible();
                }
                return None;
            }
            KeyCode::Char('O') => {
                if let Some(ref mut root) = self.root {
                    set_all_expanded(root, true);
                    self.rebuild_visible();
                }
                return None;
            }
            KeyCode::Char('C') => {
                if let Some(ref mut root) = self.root {
                    set_all_expanded(root, false);
                    root.expanded = true;
                    self.rebuild_visible();
                }
                return None;
            }
            KeyCode::Char('p') => {
                self.layout.toggle_detail();
                return None;
            }
            KeyCode::Char('r') => {
                return Some(SubjectExplorerEvent::Refresh);
            }
            KeyCode::Char('/') => {
                return Some(SubjectExplorerEvent::ActivateFilter);
            }
            _ => {}
        }

        if self.nav.handle_key(event) {
            self.update_preview();
        }
        None
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &ParsedTheme) {
        let (master_area, detail_area) = self.layout.split_areas(area);

        let rows: Vec<Row> = self
            .visible_rows
            .iter()
            .enumerate()
            .map(|(idx, r)| {
                let indent = "  ".repeat(r.depth);
                let icon = if r.is_leaf {
                    "󰈔 "
                } else if r.expanded {
                    "󰝰 "
                } else {
                    "󰉋 "
                };
                let style = if idx == self.nav.selected {
                    Style::default()
                        .bg(theme.colors.highlight)
                        .fg(theme.colors.fg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.colors.fg)
                };
                Row::new(vec![Cell::from(format!("{indent}{icon}{}", r.label))]).style(style)
            })
            .collect();

        let block = Block::default()
            .title(" Subjects ")
            .title_style(
                Style::default()
                    .fg(theme.colors.panel_title)
                    .add_modifier(Modifier::BOLD),
            )
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.colors.accent))
            .style(Style::default().bg(theme.colors.bg));

        let table = Table::new(rows, [Constraint::Min(25)]).block(block);
        frame.render_widget(table, master_area);

        if let Some(d_area) = detail_area {
            self.preview.render(frame, d_area, Some("Details"), theme);
        }
    }
}

fn flatten_node(node: &SubjectTreeNode, depth: usize, filter: &str, out: &mut Vec<FlatTreeRow>) {
    let matches_filter =
        filter.is_empty() || node.full_path.to_lowercase().contains(filter) || depth == 0;
    if matches_filter {
        out.push(FlatTreeRow {
            depth,
            full_path: node.full_path.clone(),
            nav_subject: node.nav_subject.clone(),
            label: node.label.clone(),
            is_leaf: node.is_leaf(),
            expanded: node.expanded,
            count: node.count,
            streams: node.streams.clone(),
        });
    }
    if node.expanded || !filter.is_empty() {
        for child in &node.children {
            flatten_node(child, depth + 1, filter, out);
        }
    }
}

fn toggle_expand(node: &mut SubjectTreeNode, target_path: &str) -> bool {
    if node.full_path == target_path {
        node.expanded = !node.expanded;
        return true;
    }
    for child in &mut node.children {
        if toggle_expand(child, target_path) {
            return true;
        }
    }
    false
}

fn set_all_expanded(node: &mut SubjectTreeNode, expanded: bool) {
    node.expanded = expanded;
    for child in &mut node.children {
        set_all_expanded(child, expanded);
    }
}
