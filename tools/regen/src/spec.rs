//! The schema of `spec/registers.toml` and its validation.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub meta: Meta,
    #[serde(rename = "enum", default)]
    pub enums: Vec<EnumSpec>,
    #[serde(rename = "bitfield", default)]
    pub bitfields: Vec<BitfieldSpec>,
    #[serde(rename = "block", default)]
    pub blocks: Vec<BlockSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    /// `protocol_version` is `major << 8 | minor` (§5.2).
    pub protocol_major: u8,
    pub protocol_minor: u8,
    pub default_unit_id: u8,
}

impl Meta {
    pub fn protocol_version(&self) -> u16 {
        u16::from(self.protocol_major) << 8 | u16::from(self.protocol_minor)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumSpec {
    pub name: String,
    pub doc: String,
    #[serde(default)]
    pub provisional: bool,
    pub values: Vec<EnumValueSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumValueSpec {
    pub name: String,
    pub value: u16,
    #[serde(default)]
    pub doc: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitfieldSpec {
    pub name: String,
    pub doc: String,
    #[serde(default)]
    pub provisional: bool,
    pub bits: Vec<BitSpec>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitSpec {
    pub name: String,
    pub bit: u8,
    #[serde(default)]
    pub doc: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockSpec {
    pub name: String,
    pub title: String,
    pub doc: String,
    pub base: u16,
    pub len: u32,
    /// Generate a raw register image (device blocks read in one transaction).
    #[serde(default)]
    pub image: bool,
    #[serde(rename = "register", default)]
    pub registers: Vec<RegSpec>,
    #[serde(rename = "range", default)]
    pub ranges: Vec<RangeSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TypeSpec {
    U16,
    I16,
    U32,
    I32,
}

impl TypeSpec {
    pub const fn words(self) -> u16 {
        match self {
            TypeSpec::U16 | TypeSpec::I16 => 1,
            TypeSpec::U32 | TypeSpec::I32 => 2,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            TypeSpec::U16 => "u16",
            TypeSpec::I16 => "i16",
            TypeSpec::U32 => "u32",
            TypeSpec::I32 => "i32",
        }
    }

    pub const fn variant(self) -> &'static str {
        match self {
            TypeSpec::U16 => "U16",
            TypeSpec::I16 => "I16",
            TypeSpec::U32 => "U32",
            TypeSpec::I32 => "I32",
        }
    }

    /// Inclusive bounds of the numeric value.
    pub fn bounds(self) -> (i64, i64) {
        match self {
            TypeSpec::U16 => (0, i64::from(u16::MAX)),
            TypeSpec::I16 => (i64::from(i16::MIN), i64::from(i16::MAX)),
            TypeSpec::U32 => (0, i64::from(u32::MAX)),
            TypeSpec::I32 => (i64::from(i32::MIN), i64::from(i32::MAX)),
        }
    }

    /// The "not available" sentinel of the type (wire convention): the
    /// most negative value of a signed type, all ones for an unsigned one.
    pub const fn na(self) -> u64 {
        match self {
            TypeSpec::U16 => 0xFFFF,
            TypeSpec::I16 => 0x8000,
            TypeSpec::U32 => 0xFFFF_FFFF,
            TypeSpec::I32 => 0x8000_0000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccessSpec {
    R,
    Rw,
    W,
}

impl AccessSpec {
    pub const fn variant(self) -> &'static str {
        match self {
            AccessSpec::R => "Read",
            AccessSpec::Rw => "ReadWrite",
            AccessSpec::W => "Write",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            AccessSpec::R => "R",
            AccessSpec::Rw => "R/W",
            AccessSpec::W => "W",
        }
    }
}

/// How a register that holds a version splits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionSpec {
    /// A protocol version: `major << 8 | minor`.
    Protocol,
    /// A firmware release's number (`heatbus_registers::Release`): 4 bits
    /// of major, 12 of minor.
    Release,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegSpec {
    pub addr: u16,
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeSpec,
    pub access: AccessSpec,
    pub doc: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub decimals: u8,
    #[serde(default)]
    pub nvm: bool,
    pub default: Option<i64>,
    pub range: Option<[i64; 2]>,
    pub na: Option<u64>,
    #[serde(rename = "enum")]
    pub enum_: Option<String>,
    pub bitfield: Option<String>,
    pub alias_of: Option<String>,
    /// A version, shown as `major.minor`, and which of the two.
    pub version: Option<VersionSpec>,
    /// The protocol minor that added the register; 0 for the first.
    #[serde(default)]
    pub since_minor: u8,
    #[serde(default)]
    pub provisional: bool,
}

impl RegSpec {
    pub fn last(&self) -> u32 {
        u32::from(self.addr) + u32::from(self.ty.words()) - 1
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeSpec {
    pub first: u16,
    pub last: u16,
    pub name: String,
    pub doc: String,
}

/// Largest read in one Modbus transaction (§5.2).
pub const MAX_READ: u32 = 125;

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn",
    "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self",
    "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "abstract", "become",
    "box", "do", "final", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

fn is_snake(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some('a'..='z'))
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !s.ends_with('_')
        && !s.contains("__")
        && !RUST_KEYWORDS.contains(&s)
}

fn is_pascal(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some('A'..='Z')) && chars.all(|c| c.is_ascii_alphanumeric())
}

/// `room_unit` → `RoomUnit`, `baud_115200` → `Baud115200`.
pub fn pascal(snake: &str) -> String {
    snake
        .split('_')
        .map(|part| {
            let mut c = part.chars();
            match c.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// `SensorFlags` → `sensor_flags`.
pub fn snake_of_pascal(pascal: &str) -> String {
    let mut out = String::new();
    for (i, c) in pascal.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

impl Spec {
    pub fn parse(src: &str) -> Result<Spec> {
        let mut spec: Spec = toml::from_str(src)?;
        for block in &mut spec.blocks {
            block.registers.sort_by_key(|r| r.addr);
            block.ranges.sort_by_key(|r| r.first);
        }
        let errors = spec.validate();
        if !errors.is_empty() {
            bail!("spec/registers.toml is invalid:\n  - {}", errors.join("\n  - "));
        }
        Ok(spec)
    }

    pub fn enum_by_name(&self, name: &str) -> Option<&EnumSpec> {
        self.enums.iter().find(|e| e.name == name)
    }

    pub fn bitfield_by_name(&self, name: &str) -> Option<&BitfieldSpec> {
        self.bitfields.iter().find(|b| b.name == name)
    }

    /// Every rule the generated code relies on. Returns all violations, not just the first.
    pub fn validate(&self) -> Vec<String> {
        let mut err = Vec::new();

        if self.meta.protocol_major == 0 {
            err.push("meta.protocol_major must be at least 1".into());
        }

        let mut type_names = HashSet::new();
        for e in &self.enums {
            if !is_pascal(&e.name) {
                err.push(format!("enum `{}`: name must be PascalCase", e.name));
            }
            if !type_names.insert(e.name.as_str()) {
                err.push(format!("enum `{}`: name used twice", e.name));
            }
            if e.values.is_empty() {
                err.push(format!("enum `{}`: no values", e.name));
            }
            let (mut names, mut values, mut variants) = (HashSet::new(), HashSet::new(), HashSet::new());
            for v in &e.values {
                if !is_snake(&v.name) {
                    err.push(format!("enum `{}`: value name `{}` must be snake_case", e.name, v.name));
                }
                if !names.insert(&v.name) || !variants.insert(pascal(&v.name)) {
                    err.push(format!("enum `{}`: value name `{}` used twice", e.name, v.name));
                }
                if !values.insert(v.value) {
                    err.push(format!("enum `{}`: value {} used twice", e.name, v.value));
                }
            }
        }

        for b in &self.bitfields {
            if !is_pascal(&b.name) {
                err.push(format!("bitfield `{}`: name must be PascalCase", b.name));
            }
            if !type_names.insert(b.name.as_str()) {
                err.push(format!("bitfield `{}`: name used twice", b.name));
            }
            let (mut names, mut bits) = (HashSet::new(), HashSet::new());
            for bit in &b.bits {
                if !is_snake(&bit.name) {
                    err.push(format!("bitfield `{}`: bit name `{}` must be snake_case", b.name, bit.name));
                }
                if bit.bit > 15 {
                    err.push(format!("bitfield `{}`: bit `{}` is {} > 15", b.name, bit.name, bit.bit));
                }
                if !names.insert(&bit.name) {
                    err.push(format!("bitfield `{}`: bit name `{}` used twice", b.name, bit.name));
                }
                if !bits.insert(bit.bit) {
                    err.push(format!("bitfield `{}`: bit {} used twice", b.name, bit.bit));
                }
            }
        }

        let mut block_names = HashSet::new();
        for block in &self.blocks {
            self.validate_block(block, &mut err);
            if !block_names.insert(&block.name) {
                err.push(format!("block `{}`: name used twice", block.name));
            }
        }
        err
    }

    fn validate_block(&self, block: &BlockSpec, err: &mut Vec<String>) {
        let b = &block.name;
        if !is_snake(b) {
            err.push(format!("block `{b}`: name must be snake_case"));
        }
        if block.len == 0 || u32::from(block.base) + block.len > 0x1_0000 {
            err.push(format!("block `{b}`: len {} does not fit at base {:#06x}", block.len, block.base));
        }
        if block.image && block.len > MAX_READ {
            err.push(format!("block `{b}`: an image block must be ≤{MAX_READ} registers, one read (§5.2)"));
        }
        let end = u32::from(block.base) + block.len; // exclusive

        let by_name: HashMap<&str, &RegSpec> = block.registers.iter().map(|r| (r.name.as_str(), r)).collect();
        let mut names = HashSet::new();
        let mut occupied: BTreeMap<u32, &str> = BTreeMap::new();

        for r in &block.registers {
            let at = format!("block `{b}`, register `{}` ({:#06x})", r.name, r.addr);
            if !is_snake(&r.name) {
                err.push(format!("{at}: name must be snake_case"));
            }
            if !names.insert(&r.name) {
                err.push(format!("{at}: name used twice"));
            }
            if u32::from(r.addr) < u32::from(block.base) || r.last() >= end {
                err.push(format!("{at}: outside the block"));
            }
            for word in u32::from(r.addr)..=r.last() {
                if let Some(other) = occupied.insert(word, &r.name) {
                    err.push(format!("{at}: overlaps `{other}` at {word:#06x}"));
                }
            }
            if r.doc.trim().is_empty() {
                err.push(format!("{at}: doc is empty"));
            }
            if r.decimals > 6 {
                err.push(format!("{at}: decimals > 6"));
            }
            if r.since_minor > self.meta.protocol_minor {
                err.push(format!(
                    "{at}: since_minor {} is later than the protocol's minor {}",
                    r.since_minor, self.meta.protocol_minor
                ));
            }
            if r.since_minor > 0 && r.default.is_some_and(|d| d != 0) {
                err.push(format!("{at}: added in a later minor, so its default must be 0, as the gap reads"));
            }

            self.validate_values(r, &at, err);
            if let Some(target) = &r.alias_of {
                validate_alias(r, target, &at, &by_name, err);
            }
        }

        validate_ranges(block, end, err);
    }

    /// A register's type, range, default, sentinel, enum and bitfield.
    fn validate_values(&self, r: &RegSpec, at: &str, err: &mut Vec<String>) {
        let (lo, hi) = r.ty.bounds();
        if let Some(d) = r.default
            && (d < lo || d > hi)
        {
            err.push(format!("{at}: default {d} does not fit {}", r.ty.name()));
        }
        if let Some([a, z]) = r.range {
            if a > z || a < lo || z > hi {
                err.push(format!("{at}: range [{a}, {z}] is empty or does not fit {}", r.ty.name()));
            }
            if let Some(d) = r.default
                && (d < a || d > z)
            {
                err.push(format!("{at}: default {d} is outside range [{a}, {z}]"));
            }
            if r.access == AccessSpec::R {
                err.push(format!("{at}: range on a read-only register means nothing"));
            }
        }
        if let Some(na) = r.na
            && na != r.ty.na()
        {
            err.push(format!("{at}: na must be {:#x}, the {} sentinel, not {na:#x}", r.ty.na(), r.ty.name()));
        }

        if r.enum_.is_some() && r.bitfield.is_some() {
            err.push(format!("{at}: both enum and bitfield"));
        }
        if r.version.is_some()
            && (r.enum_.is_some() || r.bitfield.is_some() || r.ty != TypeSpec::U16 || r.decimals != 0)
        {
            err.push(format!("{at}: a version is a plain u16"));
        }
        if (r.enum_.is_some() || r.bitfield.is_some()) && r.ty != TypeSpec::U16 {
            err.push(format!("{at}: enums and bitfields must be u16"));
        }
        if let Some(e) = &r.enum_ {
            match self.enum_by_name(e) {
                None => err.push(format!("{at}: unknown enum `{e}`")),
                Some(def) => {
                    if let Some(d) = r.default
                        && !def.values.iter().any(|v| i64::from(v.value) == d)
                    {
                        err.push(format!("{at}: default {d} is not a value of `{e}`"));
                    }
                }
            }
        }
        if let Some(bf) = &r.bitfield
            && self.bitfield_by_name(bf).is_none()
        {
            err.push(format!("{at}: unknown bitfield `{bf}`"));
        }
    }
}

/// An alias: read-only, and like its target in everything it shows.
fn validate_alias(r: &RegSpec, target: &str, at: &str, by_name: &HashMap<&str, &RegSpec>, err: &mut Vec<String>) {
    match by_name.get(target) {
        None => err.push(format!("{at}: alias of unknown register `{target}`")),
        Some(t) => {
            if t.alias_of.is_some() {
                err.push(format!("{at}: alias of an alias"));
            }
            if t.ty != r.ty {
                err.push(format!("{at}: type differs from `{target}`"));
            }
            if t.access == AccessSpec::W {
                err.push(format!("{at}: alias of a write-only register"));
            }
            if t.unit != r.unit || t.decimals != r.decimals || t.na != r.na {
                err.push(format!("{at}: unit, decimals and na must match `{target}`"));
            }
            if t.enum_ != r.enum_ || t.bitfield != r.bitfield {
                err.push(format!("{at}: enum and bitfield must match `{target}`"));
            }
        }
    }
    if r.access != AccessSpec::R {
        err.push(format!("{at}: an alias must be read-only"));
    }
    if r.nvm || r.default.is_some() || r.range.is_some() {
        err.push(format!("{at}: an alias has no nvm, default or range of its own"));
    }
}

/// A block's ranges: named once each, inside the block, in order and apart.
fn validate_ranges(block: &BlockSpec, end: u32, err: &mut Vec<String>) {
    let b = &block.name;
    let mut range_names = HashSet::new();
    let mut prev: Option<&RangeSpec> = None;
    for rg in &block.ranges {
        let at = format!("block `{b}`, range `{}`", rg.name);
        if !is_snake(&rg.name) {
            err.push(format!("{at}: name must be snake_case"));
        }
        if !range_names.insert(&rg.name) {
            err.push(format!("{at}: name used twice"));
        }
        if rg.first > rg.last || u32::from(rg.first) < u32::from(block.base) || u32::from(rg.last) >= end {
            err.push(format!("{at}: empty or outside the block"));
        }
        if let Some(p) = prev
            && rg.first <= p.last
        {
            err.push(format!("{at}: overlaps range `{}`", p.name));
        }
        prev = Some(rg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors_of(src: &str) -> Vec<String> {
        let spec: Spec = toml::from_str(src).unwrap();
        spec.validate()
    }

    const HEAD: &str = "[meta]\nprotocol_major = 1\nprotocol_minor = 0\ndefault_unit_id = 1\n";

    #[test]
    fn the_real_spec_is_valid() {
        let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/registers.toml")).unwrap();
        Spec::parse(&src).unwrap();
    }

    #[test]
    fn rejects_overlap_of_a_u32_with_the_next_register() {
        let src = format!(
            "{HEAD}[[block]]\nname='b'\ntitle='B'\ndoc='d'\nbase=0\nlen=10\n\
             [[block.register]]\naddr=0\nname='wide'\ntype='u32'\naccess='r'\ndoc='d'\n\
             [[block.register]]\naddr=1\nname='next'\ntype='u16'\naccess='r'\ndoc='d'\n"
        );
        let e = errors_of(&src);
        assert!(e.iter().any(|e| e.contains("overlaps `wide`")), "{e:?}");
    }

    #[test]
    fn rejects_an_image_block_longer_than_one_read() {
        let src = format!("{HEAD}[[block]]\nname='b'\ntitle='B'\ndoc='d'\nbase=0\nlen=126\nimage=true\n");
        assert!(errors_of(&src).iter().any(|e| e.contains("one read")));
    }

    #[test]
    fn rejects_bad_aliases() {
        let src = format!(
            "{HEAD}[[block]]\nname='b'\ntitle='B'\ndoc='d'\nbase=0\nlen=10\n\
             [[block.register]]\naddr=0\nname='a'\ntype='i16'\naccess='rw'\ndoc='d'\n\
             [[block.register]]\naddr=1\nname='hot_a'\ntype='u16'\naccess='rw'\nalias_of='a'\ndoc='d'\n\
             [[block.register]]\naddr=2\nname='hot_x'\ntype='u16'\naccess='r'\nalias_of='x'\ndoc='d'\n"
        );
        let e = errors_of(&src);
        assert!(e.iter().any(|e| e.contains("type differs")), "{e:?}");
        assert!(e.iter().any(|e| e.contains("must be read-only")), "{e:?}");
        assert!(e.iter().any(|e| e.contains("unknown register `x`")), "{e:?}");
    }

    #[test]
    fn na_is_the_sentinel_of_the_type() {
        let src = format!(
            "{HEAD}[[block]]\nname='b'\ntitle='B'\ndoc='d'\nbase=0\nlen=10\n\
             [[block.register]]\naddr=0\nname='t'\ntype='i16'\naccess='r'\nna=0x7FFF\ndoc='d'\n\
             [[block.register]]\naddr=1\nname='h'\ntype='u16'\naccess='r'\nna=0xFFFF\ndoc='d'\n"
        );
        let e = errors_of(&src);
        assert_eq!(e.len(), 1, "{e:?}");
        assert!(e[0].contains("na must be 0x8000"), "{e:?}");
    }

    #[test]
    fn rejects_defaults_outside_range_and_unknown_enums() {
        let src = format!(
            "{HEAD}[[block]]\nname='b'\ntitle='B'\ndoc='d'\nbase=0\nlen=10\n\
             [[block.register]]\naddr=0\nname='sp'\ntype='i16'\naccess='rw'\ndefault=400\nrange=[50,300]\ndoc='d'\n\
             [[block.register]]\naddr=1\nname='m'\ntype='u16'\naccess='rw'\nenum='Nope'\ndoc='d'\n"
        );
        let e = errors_of(&src);
        assert!(e.iter().any(|e| e.contains("outside range")), "{e:?}");
        assert!(e.iter().any(|e| e.contains("unknown enum `Nope`")), "{e:?}");
    }

    #[test]
    fn rejects_keywords_and_bad_case() {
        let src = format!(
            "{HEAD}[[enum]]\nname='lower'\ndoc='d'\nvalues=[{{name='Bad', value=1}}]\n\
             [[block]]\nname='b'\ntitle='B'\ndoc='d'\nbase=0\nlen=10\n\
             [[block.register]]\naddr=0\nname='type'\ntype='u16'\naccess='r'\ndoc='d'\n"
        );
        let e = errors_of(&src);
        assert_eq!(e.iter().filter(|e| e.to_lowercase().contains("case")).count(), 3, "{e:?}");
    }

    #[test]
    fn case_conversions() {
        assert_eq!(pascal("room_unit"), "RoomUnit");
        assert_eq!(pascal("baud_115200"), "Baud115200");
        assert_eq!(snake_of_pascal("SensorFlags"), "sensor_flags");
    }
}
