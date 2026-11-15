//! One normalized text stream with DOM provenance. Regex work scales with page
//! text, not with the sum of all ancestor subtree strings.
use super::render::block;
use super::*;
use std::ops::Range;

pub(super) struct TextIndex {
    pub text: String,
    runs: Vec<(usize, usize)>, // exclusive UTF-8 byte end, owning text node
    ranges: Vec<Range<usize>>,
    levels: Vec<usize>,
    up: Vec<Vec<usize>>,
}
impl TextIndex {
    pub fn new(doc: &Document) -> Result<Self, BrowserError> {
        let size = doc.raw.nodes.len();
        let parents: Vec<_> = (0..size)
            .map(|i| doc.parent(i).filter(|p| *p < i).unwrap_or(i))
            .collect();
        let mut levels = vec![0usize; size];
        for i in 0..size {
            if parents[i] != i {
                levels[i] = levels[parents[i]] + 1;
            }
        }
        let mut up = vec![parents];
        while (1usize << up.len()) < size {
            let last = up.last().unwrap();
            up.push((0..size).map(|i| last[last[i]]).collect());
        }
        let mut result = Self {
            text: String::new(),
            runs: vec![],
            ranges: vec![0..0; size],
            levels,
            up,
        };
        enum Event<'a> {
            Enter(usize),
            Text(usize, &'a str),
            Exit(usize),
        }
        let mut stack = vec![Event::Enter(doc.root()?)];
        let mut whitespace = None;
        while let Some(event) = stack.pop() {
            match event {
                Event::Enter(i) => {
                    let n = &doc.raw.nodes[i];
                    if !n.visible {
                        continue;
                    }
                    if block(&n.tag) || matches!(n.tag.as_str(), "td" | "th") {
                        whitespace = Some(i);
                    }
                    result.ranges[i].start = result.text.len();
                    stack.push(Event::Exit(i));
                    if n.parts.is_empty() {
                        stack.push(Event::Text(i, &n.text));
                    }
                    for part in n.parts.iter().rev() {
                        match part {
                            RawPart::Text(text) => stack.push(Event::Text(i, text)),
                            RawPart::Child(id) => {
                                if let Some(child) = doc.index.get(id) {
                                    stack.push(Event::Enter(*child));
                                }
                            }
                        }
                    }
                }
                Event::Text(i, text) => {
                    for ch in text.chars() {
                        if ch.is_whitespace() {
                            whitespace = Some(i);
                            continue;
                        }
                        if let Some(owner) = whitespace.take() {
                            if !result.text.is_empty() {
                                result.push(owner, ' ');
                            }
                        }
                        result.push(i, ch);
                    }
                }
                Event::Exit(i) => {
                    let mut start = result.ranges[i].start;
                    let mut end = result.text.len();
                    while start < end && result.text.as_bytes()[start] == b' ' {
                        start += 1;
                    }
                    while end > start && result.text.as_bytes()[end - 1] == b' ' {
                        end -= 1;
                    }
                    result.ranges[i] = start..end;
                    if block(&doc.raw.nodes[i].tag)
                        || matches!(doc.raw.nodes[i].tag.as_str(), "td" | "th")
                    {
                        whitespace = Some(i);
                    }
                }
            }
        }
        Ok(result)
    }
    fn push(&mut self, owner: usize, ch: char) {
        self.text.push(ch);
        if let Some((end, previous)) = self
            .runs
            .last_mut()
            .filter(|(_, previous)| *previous == owner)
        {
            *end = self.text.len();
            let _ = previous;
        } else {
            self.runs.push((self.text.len(), owner));
        }
    }
    fn owner(&self, position: usize) -> Option<usize> {
        let index = self
            .runs
            .partition_point(|(end, _)| *end <= position.min(self.text.len().saturating_sub(1)));
        self.runs.get(index).map(|(_, owner)| *owner)
    }
    fn common_parent(&self, mut a: usize, mut b: usize) -> usize {
        if self.levels[a] < self.levels[b] {
            std::mem::swap(&mut a, &mut b);
        }
        let difference = self.levels[a] - self.levels[b];
        for level in 0..self.up.len() {
            if difference & (1 << level) != 0 {
                a = self.up[level][a];
            }
        }
        if a == b {
            return a;
        }
        for level in (0..self.up.len()).rev() {
            if self.up[level][a] != self.up[level][b] {
                a = self.up[level][a];
                b = self.up[level][b];
            }
        }
        self.up[0][a]
    }
    pub fn find(&self, regex: &regex::Regex, exact: bool) -> BTreeMap<usize, Range<usize>> {
        if exact {
            let mut found = BTreeMap::new();
            let mut descendant = vec![false; self.ranges.len()];
            for node in (0..self.ranges.len()).rev() {
                let range = &self.ranges[node];
                let matched = !range.is_empty() && regex.is_match(&self.text[range.clone()]);
                if matched && !descendant[node] {
                    found.insert(node, range.clone());
                }
                let parent = self.up[0][node];
                if parent != node && (matched || descendant[node]) {
                    descendant[parent] = true;
                }
            }
            return found;
        }
        let mut found = BTreeMap::new();
        for hit in regex.find_iter(&self.text) {
            let (Some(start), Some(end)) = (
                self.owner(hit.start()),
                self.owner(hit.end().saturating_sub(1).max(hit.start())),
            ) else {
                continue;
            };
            let mut node = self.common_parent(start, end);
            while self.ranges[node].start > hit.start() || self.ranges[node].end < hit.end() {
                let parent = self.up[0][node];
                if parent == node {
                    break;
                }
                node = parent;
            }
            if !exact || self.ranges[node] == hit.range() {
                found.entry(node).or_insert_with(|| hit.range());
            }
        }
        found
    }
    pub fn excerpt(&self, range: &Range<usize>) -> String {
        let mut start = range.start.saturating_sub(160);
        let mut end = (range.end + 320).min(self.text.len());
        while !self.text.is_char_boundary(start) {
            start += 1;
        }
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        clip(&self.text[start..end], 300)
    }
}
