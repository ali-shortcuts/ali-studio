//! Bins: named media containers holding master clips, subclips,
//! sequence references and title plans, with searchable metadata.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

pub type ClipId = String;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MasterClip {
    pub id: ClipId,
    pub name: String,
    pub file_name: String,
    pub tape_name: Option<String>,
    pub duration_ms: u64,
    /// Metadata columns as (column, value) pairs.
    pub metadata: Vec<(String, String)>,
}

impl MasterClip {
    pub fn new(id: &str, name: &str, file_name: &str, duration_ms: u64) -> Result<Self> {
        if id.is_empty() || name.is_empty() || file_name.is_empty() {
            return Err(DriverError::Input(
                "master clip id, name and file_name must be non-empty".into(),
            ));
        }
        if duration_ms == 0 {
            return Err(DriverError::Input(format!(
                "master clip '{name}' has zero duration"
            )));
        }
        Ok(Self {
            id: id.into(),
            name: name.into(),
            file_name: file_name.into(),
            tape_name: None,
            duration_ms,
            metadata: Vec::new(),
        })
    }
    pub fn with_tape(mut self, tape: &str) -> Self {
        self.tape_name = Some(tape.into());
        self
    }
    pub fn with_metadata(mut self, column: &str, value: &str) -> Self {
        self.metadata.push((column.into(), value.into()));
        self
    }
    fn matches(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        self.name.to_lowercase().contains(&q)
            || self.file_name.to_lowercase().contains(&q)
            || self
                .tape_name
                .as_deref()
                .is_some_and(|t| t.to_lowercase().contains(&q))
            || self
                .metadata
                .iter()
                .any(|(c, v)| c.to_lowercase().contains(&q) || v.to_lowercase().contains(&q))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subclip {
    pub name: String,
    pub source: ClipId,
    pub in_ms: u64,
    pub out_ms: u64,
}

impl Subclip {
    pub fn new(name: &str, source: &str, in_ms: u64, out_ms: u64) -> Result<Self> {
        if name.is_empty() || source.is_empty() {
            return Err(DriverError::Input(
                "subclip name and source must be non-empty".into(),
            ));
        }
        if in_ms >= out_ms {
            return Err(DriverError::Input(format!(
                "subclip '{name}' in_ms {in_ms} must be < out_ms {out_ms}"
            )));
        }
        Ok(Self {
            name: name.into(),
            source: source.into(),
            in_ms,
            out_ms,
        })
    }
    pub fn duration_ms(&self) -> u64 {
        self.out_ms - self.in_ms
    }
    /// Validate against the master clip it was taken from.
    pub fn validate_against(&self, master: &MasterClip) -> Result<()> {
        if self.source != master.id {
            return Err(DriverError::Input(format!(
                "subclip '{}' source '{}' is not master '{}'",
                self.name, self.source, master.id
            )));
        }
        if self.out_ms > master.duration_ms {
            return Err(DriverError::Input(format!(
                "subclip '{}' out_ms {} exceeds master '{}' duration {} ms",
                self.name, self.out_ms, master.name, master.duration_ms
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitlePlan {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinItem {
    MasterClip(MasterClip),
    Subclip(Subclip),
    SequenceRef(String),
    Title(TitlePlan),
}

impl BinItem {
    pub fn name(&self) -> &str {
        match self {
            BinItem::MasterClip(c) => &c.name,
            BinItem::Subclip(s) => &s.name,
            BinItem::SequenceRef(n) => n,
            BinItem::Title(t) => &t.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bin {
    pub name: String,
    pub items: Vec<BinItem>,
}

impl Bin {
    pub fn new(name: &str) -> Result<Self> {
        if name.is_empty() {
            return Err(DriverError::Input("bin name must be non-empty".into()));
        }
        Ok(Self {
            name: name.into(),
            items: Vec::new(),
        })
    }

    pub fn add(&mut self, item: BinItem) -> Result<()> {
        if self.items.iter().any(|i| i.name() == item.name()) {
            return Err(DriverError::Input(format!(
                "bin '{}' already contains an item named '{}'",
                self.name,
                item.name()
            )));
        }
        if let BinItem::MasterClip(c) = &item {
            if self.master_clips().any(|m| m.id == c.id) {
                return Err(DriverError::Input(format!(
                    "bin '{}' already contains master clip id '{}'",
                    self.name, c.id
                )));
            }
        }
        self.items.push(item);
        Ok(())
    }

    pub fn master_clips(&self) -> impl Iterator<Item = &MasterClip> {
        self.items.iter().filter_map(|i| match i {
            BinItem::MasterClip(c) => Some(c),
            _ => None,
        })
    }
    pub fn subclips(&self) -> impl Iterator<Item = &Subclip> {
        self.items.iter().filter_map(|i| match i {
            BinItem::Subclip(s) => Some(s),
            _ => None,
        })
    }
    pub fn find_master(&self, id: &str) -> Option<&MasterClip> {
        self.master_clips().find(|c| c.id == id)
    }
    /// Case-insensitive search over names and metadata columns.
    pub fn search<'a>(&'a self, query: &str) -> Vec<&'a BinItem> {
        let q = query.to_lowercase();
        self.items
            .iter()
            .filter(|i| match i {
                BinItem::MasterClip(c) => c.matches(query),
                other => other.name().to_lowercase().contains(&q),
            })
            .collect()
    }
    /// Every subclip must reference a master in the same bin and fit in it.
    pub fn validate_subclips(&self) -> Result<()> {
        for s in self.subclips() {
            let master = self.find_master(&s.source).ok_or_else(|| {
                DriverError::Input(format!(
                    "subclip '{}' references unknown master '{}' in bin '{}'",
                    s.name, s.source, self.name
                ))
            })?;
            s.validate_against(master)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bin() -> Bin {
        let mut b = Bin::new("Interviews").unwrap();
        b.add(BinItem::MasterClip(
            MasterClip::new("c1", "Ali interview", "ali.mov", 60_000)
                .unwrap()
                .with_tape("TAPE01")
                .with_metadata("scene", "opening"),
        ))
        .unwrap();
        b.add(BinItem::Subclip(
            Subclip::new("Ali intro", "c1", 1_000, 9_000).unwrap(),
        ))
        .unwrap();
        b
    }

    #[test]
    fn master_clip_rejects_zero_duration() {
        assert_eq!(
            MasterClip::new("c", "n", "f.mov", 0)
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }
    #[test]
    fn subclip_rejects_inverted_range() {
        assert!(Subclip::new("s", "c1", 5_000, 5_000).is_err());
    }
    #[test]
    fn bin_rejects_duplicate_name_and_id() {
        let mut b = bin();
        assert!(b
            .add(BinItem::Title(TitlePlan {
                name: "Ali intro".into(),
                text: "x".into()
            }))
            .is_err());
        assert!(b
            .add(BinItem::MasterClip(
                MasterClip::new("c1", "other", "o.mov", 1_000).unwrap()
            ))
            .is_err());
    }
    #[test]
    fn search_matches_metadata_and_tape() {
        let b = bin();
        assert_eq!(b.search("opening").len(), 1);
        assert_eq!(b.search("tape01").len(), 1);
        assert_eq!(b.search("ali").len(), 2);
        assert!(b.search("zzz").is_empty());
    }
    #[test]
    fn subclip_beyond_master_is_input() {
        let mut b = bin();
        b.add(BinItem::Subclip(
            Subclip::new("too long", "c1", 0, 61_000).unwrap(),
        ))
        .unwrap();
        let e = b.validate_subclips().unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        assert!(e.message().contains("too long"));
    }
    #[test]
    fn subclip_unknown_master_is_input() {
        let mut b = Bin::new("B").unwrap();
        b.add(BinItem::Subclip(
            Subclip::new("orphan", "nope", 0, 1_000).unwrap(),
        ))
        .unwrap();
        assert!(b.validate_subclips().is_err());
    }
}
