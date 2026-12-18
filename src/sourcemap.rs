//! Virtual global byte offsets across the entry source and imported modules.
//!
//! AST `Span`s stay a simple pair of byte offsets, but spans originating in an
//! imported module are shifted by that module's base offset in a `SourceMap`.
//! Diagnostics locate the owning file from the global offset. Buckets are
//! separated by a one-byte gap so a span ending at EOF cannot alias the next
//! file's first byte. Offsets remain UTF-8 bytes; line/column rendering stays
//! char-based.

/// One source file occupying `[base, base + src.len()]` in the global offset
/// space.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub name: String,
    pub src: String,
    pub base: usize,
}

/// Ordered collection of source files keyed by virtual byte offsets.
#[derive(Debug, Default, Clone)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
    /// Next free global offset. A one-byte gap is kept after every file.
    pub next: usize,
}

impl SourceMap {
    /// Create an empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a map containing the entry source at base offset 0.
    pub fn with_entry(name: impl Into<String>, src: impl Into<String>) -> Self {
        let src = src.into();
        let mut map = Self::new();
        map.files.push(SourceFile {
            name: name.into(),
            src,
            base: 0,
        });
        map.next = map.files[0].src.len().saturating_add(1);
        map
    }

    /// Append `src` at the next available global offset and return its base.
    pub fn add(&mut self, name: impl Into<String>, src: impl Into<String>) -> usize {
        let base = self.next;
        self.add_at(name, src, base)
    }

    /// Append `src` at an explicit base offset and return that base. Used for
    /// REPL segments whose offsets are dictated by a physical buffer.
    pub fn add_at(
        &mut self,
        name: impl Into<String>,
        src: impl Into<String>,
        base: usize,
    ) -> usize {
        let src = src.into();
        let end = base.saturating_add(src.len()).saturating_add(1);
        self.files.push(SourceFile {
            name: name.into(),
            src,
            base,
        });
        self.files.sort_by_key(|f| f.base);
        if end > self.next {
            self.next = end;
        }
        base
    }

    /// Reserve global offsets through `end` (inclusive) so later files cannot
    /// overlap a physically concatenated REPL buffer. Never shrinks `next`.
    #[allow(dead_code)] // Used by REPL source-map integration (#58).
    pub fn reserve_to(&mut self, end: usize) {
        let next = end.saturating_add(1);
        if next > self.next {
            self.next = next;
        }
    }

    /// Locate a global byte offset in the file with the largest base <=
    /// `global`. Returns `(name, src, local_offset)`. Offsets past that file's
    /// end (for example in a reserved gap) clamp to the file's EOF; an empty
    /// map or an offset before the first base returns `None`.
    pub fn locate(&self, global: usize) -> Option<(&str, &str, usize)> {
        let first = self.files.first()?;
        if global < first.base {
            return None;
        }
        let idx = match self.files.binary_search_by_key(&global, |f| f.base) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let file = &self.files[idx];
        let local = global.saturating_sub(file.base).min(file.src.len());
        Some((&file.name, &file.src, local))
    }

    /// Display name of the entry file (first registered file), if any.
    pub fn entry_name(&self) -> Option<&str> {
        self.files.first().map(|f| f.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_map_has_no_locations() {
        let map = SourceMap::new();
        assert!(map.locate(0).is_none());
        assert!(map.entry_name().is_none());
    }

    #[test]
    fn entry_and_add_use_gapped_global_offsets() {
        let mut map = SourceMap::with_entry("entry.rsp", "abc");
        assert_eq!(map.locate(0), Some(("entry.rsp", "abc", 0)));
        assert_eq!(map.locate(3), Some(("entry.rsp", "abc", 3)));

        let base = map.add("mod.rsp", "defg");
        // One-byte gap after the entry source's EOF position.
        assert_eq!(base, 4);
        assert_eq!(map.locate(4), Some(("mod.rsp", "defg", 0)));
        assert_eq!(map.locate(7), Some(("mod.rsp", "defg", 3)));
        assert_eq!(map.locate(8), Some(("mod.rsp", "defg", 4)));
    }

    #[test]
    fn add_at_places_segment_and_gaps_fall_back_to_previous_eof() {
        let mut map = SourceMap::with_entry("entry.rsp", "abc");
        assert_eq!(map.add_at("seg.rsp", "xy", 10), 10);
        // Reserved gap between entry EOF (3) and segment base (10).
        assert_eq!(map.locate(5), Some(("entry.rsp", "abc", 3)));
        assert_eq!(map.locate(10), Some(("seg.rsp", "xy", 0)));
        assert_eq!(map.locate(12), Some(("seg.rsp", "xy", 2)));
        // `next` advanced past the segment plus its gap.
        assert_eq!(map.add("next.rsp", "z"), 13);
    }

    #[test]
    fn reserve_to_prevents_overlap_with_concatenated_buffer() {
        let mut map = SourceMap::with_entry("entry.rsp", "abc");
        map.reserve_to(20);
        let base = map.add("mod.rsp", "m");
        assert_eq!(base, 21);
        assert_eq!(map.locate(20), Some(("entry.rsp", "abc", 3)));
        assert_eq!(map.locate(21), Some(("mod.rsp", "m", 0)));

        // Reserving a smaller end keeps the existing reservation.
        map.reserve_to(5);
        assert_eq!(map.add("other.rsp", "o"), 23);
    }

    #[test]
    fn locate_preserves_utf8_byte_offsets() {
        let src = "éx";
        let map = SourceMap::with_entry("u.rsp", src);
        let x = src.find('x').unwrap(); // byte offset 2
        assert_eq!(map.locate(x), Some(("u.rsp", src, 2)));
        assert_eq!(map.locate(src.len()), Some(("u.rsp", src, 3)));
    }

    #[test]
    fn locate_before_first_base_returns_none() {
        let mut map = SourceMap::new();
        map.add_at("late.rsp", "abc", 5);
        assert!(map.locate(4).is_none());
        assert_eq!(map.locate(5), Some(("late.rsp", "abc", 0)));
    }
}
