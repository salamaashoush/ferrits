//! ICU's data package, read and written here rather than by `icupkg`.
//!
//! `icudt78l.dat` is 31.6 MB and is the whole of what a program carrying
//! `Intl` used to weigh. Almost none of it is reached: a program that formats
//! a number in `de-DE` wants three resource bundles out of 4,305 items, and
//! the rest is every other locale's currencies, time zones, collation tables
//! and break dictionaries.
//!
//! **This is not a filter, it is a dependency closure.** A bundle names its
//! parent by truncation, `de_DE.res` to `de.res` to `root.res`; it may be an
//! alias for another locale, which is how `nb` reaches `no`; and it may name
//! an item outright, which is how `coll/root.res` reaches `coll/ucadata.icu`.
//! Dropping any of those produces a package ICU opens and then fails to read,
//! which is a run-time error in a program that compiled.
//!
//! The rules are `icupkg`'s own, read out of `tools/toolutil/pkgitems.cpp`,
//! and this is those rules rather than that tool: shelling out to a program
//! that may not be installed would put the machine back in the answer, which
//! is what vendoring the library took out of it.
//!
//! Where this is deliberately wider than `icupkg` is the alias case. That tool
//! resolves a bundle's keys through the pool bundle to find the ones named
//! `%%ALIAS` and `%%Parent`; here any top-level string that names a sibling
//! bundle is taken as one. Reading the key pool would be exact and the cost of
//! being wide is one bundle of a few hundred bytes, where the cost of being
//! narrow is a program that does not run.

use std::collections::{BTreeSet, VecDeque};

/// One entry in the package, under the name the TOC gives it with the
/// `icudt78l/` tree prefix taken off.
pub struct Item {
    pub name: String,
    pub data: Vec<u8>,
}

pub struct Package {
    /// The `UDataInfo` header, kept whole: it says which endianness and
    /// charset the package is in, and a slice of it is the same package.
    header: Vec<u8>,
    prefix: String,
    pub items: Vec<Item>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

impl Package {
    /// The package as its TOC describes it.
    ///
    /// `ToCP` is the format: a `DataHeader`, then a count, then a pair of
    /// offsets per item, then the names, then the data. Every offset is from
    /// the end of the header, every item's length is a multiple of sixteen,
    /// and the names are sorted. All four are relied on by `write`.
    pub fn read(bytes: &[u8]) -> Result<Package, String> {
        let header_size = u16_at(bytes, 0).ok_or("the package is shorter than its header")? as usize;
        if bytes.get(2) != Some(&0xda) || bytes.get(3) != Some(&0x27) {
            return Err("this is not an ICU data package: the magic bytes are wrong".into());
        }
        if bytes.get(12..16) != Some(b"CmnD") {
            return Err("this is not an ICU data package: the format is not `CmnD`".into());
        }
        let toc = header_size;
        let count = u32_at(bytes, toc).ok_or("the package has no item count")? as usize;
        let mut offsets = Vec::with_capacity(count);
        for i in 0..count {
            let at = toc + 4 + i * 8;
            let name = u32_at(bytes, at).ok_or("an item's name offset is past the end")? as usize;
            let data = u32_at(bytes, at + 4).ok_or("an item's data offset is past the end")? as usize;
            offsets.push((name, data));
        }
        let mut prefix = String::new();
        let mut items = Vec::with_capacity(count);
        for (i, (name_at, data_at)) in offsets.iter().enumerate() {
            let start = toc + name_at;
            let end = bytes[start..]
                .iter()
                .position(|b| *b == 0)
                .ok_or("an item name is not terminated")?
                + start;
            let full = std::str::from_utf8(&bytes[start..end])
                .map_err(|_| "an item name is not text")?
                .to_string();
            // The tree prefix, which every name carries and which `write` puts
            // back. It is the package's own name, so it is read rather than
            // written down: an ICU upgrade changes it.
            let name = match full.split_once('/') {
                Some((tree, rest)) => {
                    if prefix.is_empty() {
                        prefix = tree.to_string();
                    }
                    rest.to_string()
                }
                None => full,
            };
            let from = toc + data_at;
            let to = match offsets.get(i + 1) {
                Some((_, next)) => toc + next,
                None => bytes.len(),
            };
            if to > bytes.len() || from > to {
                return Err(format!("item `{name}` runs past the end of the package"));
            }
            items.push(Item { name, data: bytes[from..to].to_vec() });
        }
        Ok(Package { header: bytes[..header_size].to_vec(), prefix, items })
    }

    pub fn find(&self, name: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.name == name)
    }

    /// The named items as a package of their own.
    ///
    /// The names go back in sorted, which is what ICU's own binary search over
    /// the TOC needs, and the first item is padded to a sixteen-byte boundary,
    /// which is what `icupkg` does and what the alignment of everything after
    /// it depends on.
    pub fn write(&self, keep: &BTreeSet<String>) -> Vec<u8> {
        let mut kept: Vec<&Item> = self.items.iter().filter(|i| keep.contains(&i.name)).collect();
        kept.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<String> = kept.iter().map(|i| format!("{}/{}", self.prefix, i.name)).collect();
        let count = kept.len();
        let basename_offset = 4 + 8 * count;
        let pool: usize = names.iter().map(|n| n.len() + 1).sum();
        let mut first = basename_offset + pool;
        let pad = (16 - (first % 16)) % 16;
        first += pad;

        let mut out = self.header.clone();
        out.extend_from_slice(&u32::try_from(count).unwrap_or(0).to_le_bytes());
        let mut name_at = basename_offset;
        let mut data_at = first;
        for (item, name) in kept.iter().zip(&names) {
            out.extend_from_slice(&u32::try_from(name_at).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&u32::try_from(data_at).unwrap_or(0).to_le_bytes());
            name_at += name.len() + 1;
            data_at += item.data.len();
        }
        for name in &names {
            out.extend_from_slice(name.as_bytes());
            out.push(0);
        }
        // `icupkg` pads with 0xaa rather than zero, so a reader that walks off
        // the end of the names lands on something that is obviously not a name.
        out.extend(std::iter::repeat_n(0xaa, pad));
        for item in kept {
            out.extend_from_slice(&item.data);
        }
        out
    }

    /// One string taken out of one bundle, where the item and the string are
    /// there and the bundle is one this can rewrite; otherwise the package is
    /// left as it was.
    pub fn drop_string(&mut self, item: &str, key: &str) {
        let Some(item) = self.items.iter_mut().find(|i| i.name == item) else { return };
        if let Some(data) = without_string(&item.data, key) {
            item.data = data;
        }
    }

    /// Everything the named items need, which is what makes this a package
    /// rather than a selection.
    pub fn closure(&self, roots: &BTreeSet<String>) -> BTreeSet<String> {
        let present: BTreeSet<&str> = self.items.iter().map(|i| i.name.as_str()).collect();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        for r in roots {
            if present.contains(r.as_str()) {
                queue.push_back(r.clone());
            }
        }
        while let Some(name) = queue.pop_front() {
            if !seen.insert(name.clone()) {
                continue;
            }
            for dep in self.deps_of(&name) {
                if present.contains(dep.as_str()) && !seen.contains(&dep) {
                    queue.push_back(dep);
                }
            }
        }
        seen
    }

    /// What one item names.
    fn deps_of(&self, name: &str) -> Vec<String> {
        let mut out = Vec::new();
        let (dir, base) = match name.rsplit_once('/') {
            Some((d, b)) => (format!("{d}/"), b),
            None => (String::new(), name),
        };
        if !base.ends_with(".res") {
            return out;
        }
        let stem = &base[..base.len() - 4];
        // What the bundle says of itself: a supplemental table is opened
        // without fallback and has no parent, and only a bundle built against
        // the pool reads it. Both edges on every bundle put the main tree's
        // root and pool, 300 KB, under `metadata.res` in a program that
        // formats nothing.
        let attributes = self.find(name).map_or(URES_ATT_USES_POOL_BUNDLE, |item| res_attributes(&item.data));
        // The parent, by truncating at the last `_`, and `root` where there is
        // none. `root` itself has no parent, which is where the walk stops.
        if stem != "root" && attributes & URES_ATT_NO_FALLBACK == 0 {
            let parent = match stem.rsplit_once('_') {
                Some((head, _)) => head.to_string(),
                None => "root".to_string(),
            };
            out.push(format!("{dir}{parent}.res"));
        }
        if attributes & URES_ATT_USES_POOL_BUNDLE != 0 {
            out.push(format!("{dir}pool.res"));
        }
        let Some(item) = self.find(name) else { return out };
        let pool = self.find(&format!("{dir}pool.res")).map(|p| p.data.as_slice());
        for target in aliases(&item.data, pool) {
            // An alias with a leading slash names another package or is a
            // run-time sideways lookup, and neither is an item here.
            if target.starts_with('/') {
                continue;
            }
            let id = target.split('/').next().unwrap_or("");
            if id.is_empty() {
                continue;
            }
            out.push(format!("{dir}{id}.res"));
            // A `%%DEPENDENCY` names an item outright rather than a bundle,
            // which is how collation reaches `ucadata.icu`.
            out.push(format!("{dir}{id}"));
        }
        out
    }
}

/// A bundle with one top-level string taken out of its sixteen-bit area.
///
/// The string's units go and every offset past them moves down: a string or a
/// sixteen-bit container past them, a sixteen-bit table's strings past them,
/// and everything in the thirty-two-bit area after the sixteen-bit one. What
/// goes is a multiple of sixteen bytes, because a binary resource is aligned
/// to sixteen and a collation's is read in place; the few units short of that
/// stay where they were, unread. The resource the key named becomes the empty
/// string at offset zero.
///
/// A bundle built against the pool is refused rather than rewritten: its
/// sixteen-bit offsets are split between two areas, and nothing this is used
/// for is one.
fn without_string(item: &[u8], key: &str) -> Option<Vec<u8>> {
    let header = usize::from(u16_at(item, 0)?);
    if item.get(12..16) != Some(b"ResB") { return None; }
    let body = item.get(header..)?;
    let index = |i: usize| u32_at(body, 4 + 4 * i);
    if (index(0)? & 0xff) <= 6 || index(5)? & URES_ATT_USES_POOL_BUNDLE != 0 { return None; }
    let units = index(1)? as usize * 4;
    let top16 = index(6)? as usize * 4;
    let unit = |at: usize| u16_at(body, units + 2 * at);
    if unit(0)? != 0 { return None; }

    let root = u32_at(body, 0)?;
    let (slot, string) = top_level(body, units, root, key)?;
    if res_type(string) != 6 { return None; }
    let start = (string & 0x0fff_ffff) as usize;
    let first = unit(start)?;
    let end = if first < 0xdc00 {
        let mut at = start;
        while unit(at)? != 0 { at += 1; }
        at + 1
    } else if first < 0xdfef {
        start + 1 + usize::from(first & 0x3ff)
    } else if first < 0xdfff {
        start + 2 + ((usize::from(first - 0xdfef) << 16) | usize::from(unit(start + 1)?))
    } else {
        start + 3 + ((usize::from(unit(start + 1)?) << 16) | usize::from(unit(start + 2)?))
    };
    let gone = (end - start) / 8 * 8;
    if gone == 0 || units + 2 * end > top16 { return None; }
    let past = start + gone;

    let moved = |word: u32| -> u32 {
        let offset = (word & 0x0fff_ffff) as usize;
        let kind = word & 0xf000_0000;
        let offset = match res_type(word) {
            5 | 6 | 9 if offset >= past => offset - gone,
            0 | 1 | 2 | 3 | 4 | 8 | 14 if offset * 4 >= top16 => offset - gone / 2,
            _ => offset,
        };
        kind | u32::try_from(offset).unwrap_or(0)
    };
    let mut out = body.to_vec();
    let put32 = |out: &mut Vec<u8>, at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let put16 = |out: &mut Vec<u8>, at: usize, v: u16| out[at..at + 2].copy_from_slice(&v.to_le_bytes());

    // Every resource word, found by walking from the root and patched where
    // it sits in the original; the splice below moves them all at once.
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut words: Vec<usize> = Vec::new();
    let mut queue: VecDeque<u32> = VecDeque::from([root]);
    while let Some(word) = queue.pop_front() {
        if !seen.insert(word) { continue; }
        let offset = (word & 0x0fff_ffff) as usize;
        match res_type(word) {
            2 if offset != 0 => {
                let at = offset * 4;
                let count = usize::from(u16_at(body, at)?);
                let values = at + 2 + 2 * count + if count % 2 == 0 { 2 } else { 0 };
                for i in 0..count { words.push(values + 4 * i); queue.push_back(u32_at(body, values + 4 * i)?); }
            }
            4 if offset != 0 => {
                let at = offset * 4;
                let count = u32_at(body, at)? as usize;
                let values = at + 4 + 4 * count;
                for i in 0..count { words.push(values + 4 * i); queue.push_back(u32_at(body, values + 4 * i)?); }
            }
            8 if offset != 0 => {
                let at = offset * 4;
                let count = u32_at(body, at)? as usize;
                for i in 0..count { words.push(at + 4 + 4 * i); queue.push_back(u32_at(body, at + 4 + 4 * i)?); }
            }
            5 | 9 => {
                let at = units + 2 * offset;
                let count = usize::from(u16_at(body, at)?);
                let values = if res_type(word) == 5 { at + 2 + 2 * count } else { at + 2 };
                for i in 0..count {
                    let v = usize::from(u16_at(body, values + 2 * i)?);
                    if v >= past { put16(&mut out, values + 2 * i, u16::try_from(v - gone).ok()?); }
                }
            }
            _ => {}
        }
    }
    put32(&mut out, 0, moved(root));
    for at in words {
        let word = u32_at(body, at)?;
        put32(&mut out, at, if at == slot { 0x6000_0000 } else { moved(word) });
    }
    // The tops of the resources, the bundle and the sixteen-bit area.
    for i in [2, 3, 6] {
        put32(&mut out, 4 + 4 * i, index(i)? - u32::try_from(gone / 2).ok()?);
    }
    out.drain(units + 2 * start..units + 2 * past);
    let mut item_out = item[..header].to_vec();
    item_out.extend_from_slice(&out);
    Some(item_out)
}

/// Where a top-level key's resource word sits in a bundle and what it is.
fn top_level(body: &[u8], units: usize, root: u32, key: &str) -> Option<(usize, u32)> {
    let offset = (root & 0x0fff_ffff) as usize;
    let name_at = |k: usize| -> Option<&str> {
        let end = body.get(k..)?.iter().position(|b| *b == 0)? + k;
        std::str::from_utf8(&body[k..end]).ok()
    };
    match res_type(root) {
        2 => {
            let at = offset * 4;
            let count = usize::from(u16_at(body, at)?);
            let values = at + 2 + 2 * count + if count % 2 == 0 { 2 } else { 0 };
            (0..count).find_map(|i| {
                let k = usize::from(u16_at(body, at + 2 + 2 * i)?);
                (k < units && name_at(k)? == key).then(|| Some((values + 4 * i, u32_at(body, values + 4 * i)?)))?
            })
        }
        _ => None,
    }
}

const URES_ATT_NO_FALLBACK: u32 = 1;
const URES_ATT_USES_POOL_BUNDLE: u32 = 4;

/// The attribute bits of a resource bundle's index, `uresdata.h`'s, or none
/// for an item that is not a bundle.
fn res_attributes(item: &[u8]) -> u32 {
    let Some(header_size) = u16_at(item, 0).map(usize::from) else { return 0 };
    let Some(body) = item.get(header_size..) else { return 0 };
    if item.get(12..16) != Some(b"ResB") { return 0; }
    let index_len = u32_at(body, 4).map_or(0, |v| (v & 0xff) as usize);
    if index_len > 5 { u32_at(body, 4 + 5 * 4).map_or(0, |v| v & 0xf) } else { 0 }
}

/// Every locale a bundle names, from its aliases and its top-level strings.
///
/// The resource format is a root resource and an index array, then a tree of
/// tables and arrays. A resource word is a four-bit type and a twenty-eight
/// bit offset in units of four bytes; the types that can name another bundle
/// are the alias, at any depth, and a string at the top, which is where
/// `%%ALIAS` and `%%Parent` live.
fn aliases(item: &[u8], pool: Option<&[u8]>) -> Vec<String> {
    let Some(header_size) = u16_at(item, 0).map(usize::from) else { return Vec::new() };
    if header_size >= item.len() {
        return Vec::new();
    }
    let body = &item[header_size..];
    // Only a resource bundle has this shape. Anything else in the package is
    // a table of its own kind and names nothing.
    if body.get(12..16) != Some(b"ResB") && item.get(12..16) != Some(b"ResB") {
        return Vec::new();
    }
    let Some(root) = u32_at(body, 0) else { return Vec::new() };
    let bundle = Bundle::of(body, pool);
    let mut out = Vec::new();
    let mut depth_one = Vec::new();
    walk(&bundle, root, 0, &mut out, &mut depth_one);
    // A top-level string that names a sibling bundle is an alias or a parent.
    // Which of the two it is takes the key pool to say, and neither changes
    // what has to be kept.
    for s in depth_one {
        if !s.is_empty()
            && s.len() < 40
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            out.push(s);
        }
    }
    out
}

/// A bundle's body and the two string areas a `URES_STRING_V2` may live in.
///
/// Version 3 packs most strings into a sixteen-bit area, and the ones many
/// bundles share into the pool bundle's. An offset below `pool_limit` is the
/// pool's and the rest are this bundle's, which is the whole of the rule and
/// is why the pool has to be read: `en_GB`'s `%%Parent` is `en_001`, a string
/// most English bundles carry, so it is pooled. Reading only the local area
/// missed it, `en_001.res` was not kept, and every English date lost its month
/// names while still formatting.
struct Bundle<'a> {
    body: &'a [u8],
    local16: usize,
    pool16: Option<(&'a [u8], usize)>,
    pool_limit: usize,
    /// Where a sixteen-bit table's items stop being the pool's strings and
    /// start being this bundle's, which is a different limit from the one a
    /// string resource uses and is why both are here.
    pool16_limit: usize,
}

impl<'a> Bundle<'a> {
    fn of(body: &'a [u8], pool: Option<&'a [u8]>) -> Bundle<'a> {
        let index_len = u32_at(body, 4).map_or(0, |v| (v & 0xff) as usize);
        let keys_top = u32_at(body, 8).map_or(0, |v| v as usize);
        let attributes =
            if index_len > 5 { u32_at(body, 4 + 5 * 4).unwrap_or(0) } else { 0 };
        // Bits 23..0 are in the length word and 27..24 in the attributes.
        let pool_limit = (u32_at(body, 4).unwrap_or(0) >> 8) as usize
            | (((attributes & 0xf000) as usize) << 12);
        let pool16 = pool.and_then(|p| {
            let hs = u16_at(p, 0)? as usize;
            let pb = p.get(hs..)?;
            let top = u32_at(pb, 8)? as usize;
            Some((pb, top * 4))
        });
        Bundle {
            body,
            local16: keys_top * 4,
            pool16,
            pool_limit,
            pool16_limit: (attributes >> 16) as usize,
        }
    }
}

fn res_type(res: u32) -> u32 {
    res >> 28
}

fn res_offset(res: u32) -> usize {
    ((res & 0x0fff_ffff) as usize) * 4
}

/// A string held the way an alias and a plain string are: a length and then
/// UTF-16. `URES_STRING_V2` is the packed form and is never an alias, so a
/// walk looking for one reads only this.
fn string_at(b: &Bundle<'_>, res: u32) -> Option<String> {
    if res_type(res) == 6 {
        // `URES_STRING_V2`: a sixteen-bit offset into one of the two areas,
        // and a length that is either implicit to a NUL or written in the
        // trail surrogates in front of the text.
        let off = (res & 0x0fff_ffff) as usize;
        let (area, at) = if off < b.pool_limit {
            let (p, base) = b.pool16?;
            (p, base + off * 2)
        } else {
            (b.body, b.local16 + (off - b.pool_limit) * 2)
        };
        let first = u16_at(area, at)?;
        let (start, len) = if !(0xdc00..=0xdfff).contains(&first) {
            let mut n = 0;
            while u16_at(area, at + n * 2)? != 0 {
                n += 1;
                if n > 4096 {
                    return None;
                }
            }
            (at, n)
        } else if first < 0xdfef {
            (at + 2, usize::from(first & 0x3ff))
        } else if first < 0xdfff {
            let lo = u16_at(area, at + 2)?;
            (at + 4, ((usize::from(first) - 0xdfef) << 16) | usize::from(lo))
        } else {
            let hi = u16_at(area, at + 2)?;
            let lo = u16_at(area, at + 4)?;
            (at + 6, (usize::from(hi) << 16) | usize::from(lo))
        };
        if len > 4096 {
            return None;
        }
        let mut s = String::with_capacity(len);
        for i in 0..len {
            s.push(char::from_u32(u32::from(u16_at(area, start + i * 2)?))?);
        }
        return Some(s);
    }
    let at = res_offset(res);
    let len = u32_at(b.body, at)? as usize;
    if len > 4096 {
        return None;
    }
    let mut s = String::with_capacity(len);
    for i in 0..len {
        let unit = u16_at(b.body, at + 4 + i * 2)?;
        s.push(char::from_u32(u32::from(unit))?);
    }
    Some(s)
}

fn walk(b: &Bundle<'_>, res: u32, depth: u32, out: &mut Vec<String>, top: &mut Vec<String>) {
    let body = b.body;
    // A bundle deeper than this is a table of formats rather than of names,
    // and the walk is bounded so a malformed item cannot loop forever.
    if depth > 8 {
        return;
    }
    match res_type(res) {
        // URES_ALIAS
        3 => {
            if let Some(s) = string_at(b, res) {
                out.push(s);
            }
        }
        // A string at the top, which is where `%%ALIAS` and `%%Parent` are.
        // Both forms, because version 3 packs most of them.
        0 | 6 => {
            if depth == 1
                && let Some(s) = string_at(b, res)
            {
                top.push(s);
            }
        }
        // URES_TABLE: a sixteen-bit count, that many sixteen-bit keys, then
        // the items on the next four-byte boundary.
        2 => {
            let at = res_offset(res);
            let Some(count) = u16_at(body, at).map(usize::from) else { return };
            let items = at + 2 + count * 2;
            let items = items.div_ceil(4) * 4;
            for i in 0..count {
                let Some(child) = u32_at(body, items + i * 4) else { return };
                walk(b, child, depth + 1, out, top);
            }
        }
        // URES_TABLE32: a thirty-two-bit count, that many key offsets, then
        // the items.
        4 => {
            let at = res_offset(res);
            let Some(count) = u32_at(body, at).map(|c| c as usize) else { return };
            if count > 1 << 20 {
                return;
            }
            for i in 0..count {
                let Some(child) = u32_at(body, at + 4 + count * 4 + i * 4) else { return };
                walk(b, child, depth + 1, out, top);
            }
        }
        // URES_ARRAY
        8 => {
            let at = res_offset(res);
            let Some(count) = u32_at(body, at).map(|c| c as usize) else { return };
            if count > 1 << 20 {
                return;
            }
            for i in 0..count {
                let Some(child) = u32_at(body, at + 4 + i * 4) else { return };
                walk(b, child, depth + 1, out, top);
            }
        }
        // The sixteen-bit table and array, whose items are string offsets
        // rather than resource words. An alias bundle is one of these and
        // nothing else: `coll/nb.res` is 96 bytes holding one `%%ALIAS` that
        // says `no`, and skipping the type meant Norwegian sorted as German
        // while the program ran and said nothing.
        5 | 9 => {
            let at = b.local16 + ((res & 0x0fff_ffff) as usize) * 2;
            let Some(count) = u16_at(body, at).map(usize::from) else { return };
            // A table has its keys between the count and the items; an array
            // has none.
            let items = if res_type(res) == 5 { at + (count + 1) * 2 } else { at + 2 };
            for i in 0..count {
                let Some(v) = u16_at(body, items + i * 2).map(usize::from) else { return };
                // ICU's own mapping from a sixteen-bit item to a string
                // resource: below the limit it is the pool's own offset, and
                // above it, it is rebased onto this bundle's.
                let off = if v < b.pool16_limit { v } else { v - b.pool16_limit + b.pool_limit };
                let child = (6u32 << 28) | (off as u32);
                walk(b, child, depth + 1, out, top);
            }
        }
        _ => {}
    }
}

/// What a program asks of the locale data, gathered while it is lowered.
///
/// Every option here is written at the call, so the set is known before the
/// program runs; a locale that is not is what `dynamic` records, and a program
/// with one carries whatever `--icu` names instead.
#[derive(Default, Clone)]
pub struct Needs {
    /// The tags written at a call, as written. ICU's own spelling is derived
    /// from these rather than stored: `de-DE` wants `de_DE`, `de` and `root`.
    pub locales: BTreeSet<String>,
    /// A locale this could not read, which is a program that builds its tag
    /// rather than writing it. Nothing narrower than every locale is safe
    /// then, so the slice is the whole package unless `--icu` names a set.
    pub dynamic: bool,
    /// Whether an amount is ever in a currency or a unit, which are the two
    /// packages a number format may reach beyond its own bundle.
    pub currency: bool,
    pub unit: bool,
}

impl Needs {
    /// A written tag, in the spelling ICU gives its bundles.
    ///
    /// Two things a tag carries that a bundle's name does not. The extensions,
    /// which start at the first one-character subtag and are keywords rather
    /// than part of the name: `th-TH-u-ca-buddhist` reads `th_TH.res` and
    /// picks a calendar inside it, and taking the tag whole found no bundle at
    /// all, so Thai formatted as English. And the case, which is the tag's to
    /// vary and the bundle's to fix: `zh-hans-cn` is `zh_Hans_CN.res`, one
    /// spelling however the call wrote it.
    pub fn saw(&mut self, tag: &str) {
        let mut parts: Vec<String> = Vec::new();
        for (i, p) in tag.split(['-', '_']).enumerate() {
            if p.len() == 1 {
                break;
            }
            if p.is_empty() || !p.bytes().all(|c| c.is_ascii_alphanumeric()) {
                // A tag this cannot spell is one ICU may canonicalise into
                // something else entirely, and guessing narrows the slice on a
                // guess. It is the whole package instead.
                self.dynamic = true;
                return;
            }
            parts.push(subtag_case(p, i));
        }
        if parts.is_empty() {
            self.dynamic = true;
            return;
        }
        self.locales.insert(parts.join("_"));
    }
}

/// One subtag as a bundle name spells it: the language lowercase, a script
/// with one capital, and a region or a variant in capitals.
fn subtag_case(p: &str, at: usize) -> String {
    if at == 0 {
        return p.to_ascii_lowercase();
    }
    if p.len() == 4 && p.bytes().all(|c| c.is_ascii_alphabetic()) {
        let mut out = p.to_ascii_lowercase();
        out[..1].make_ascii_uppercase();
        return out;
    }
    p.to_ascii_uppercase()
}

/// The items a program needs, which is the roots of the closure.
///
/// Two axes, and the compiler is in a position no engine is on either: the API
/// table is the whole surface, so an `Intl.Collator` no program reaches is
/// statically visible and its hundred bundles go; and every locale is written
/// at a call, so the tags are known before the program runs.
pub fn roots(pkg: &Package, needs: &Needs, surfaces: &Surfaces, all: &[String]) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut want = |name: &str| out.insert(name.to_string());
    // What opening ICU at all needs. None of it is per locale and all of it
    // is small: the tag aliases, the keyword types and the package's version.
    want("metadata.res");
    want("keyTypeData.res");
    want("icuver.res");
    want("icustd.res");
    // What a formatter reads and a collator does not: the supplemental tables
    // a number, a date or a currency is written by, the numbering systems, the
    // plural rules, the currency bundles and the locale matcher's data. A
    // program that only compares strings carries none of it, which in one
    // whose only `Intl` is `localeCompare` was half its ICU.
    let formats = surfaces.number || surfaces.list || surfaces.plural || surfaces.relative || surfaces.display
        || surfaces.datetime || surfaces.duration || surfaces.locale || surfaces.zone || surfaces.supported
        || surfaces.segmenter;
    // The main tree's own root, pool and index, which every locale's main
    // bundle is read through. A collator reads the `coll/` tree, which has
    // its own, and nothing of a locale's main bundle: a program whose only
    // `Intl` is comparing strings carried the main tree's 300 KB for nothing.
    if formats {
        want("root.res");
        want("pool.res");
        want("res_index.res");
        want("supplementalData.res");
        want("numberingSystems.res");
        want("langInfo.res");
    }
    // The NFKC table, which is not compiled into the library the way NFC and
    // NFD are. The dictionary break iterators normalise before they look a
    // word up, so without it Japanese came back as one segment rather than
    // four and nothing said why. 55 KB, and several other paths reach it.
    if formats || surfaces.normalize {
        want("nfkc.nrm");
    }
    // Every BCP-47 keyword type alias, whatever the name suggests:
    // `gregory` to `gregorian` and `phonebk` to `phonebook` are both in here,
    // and without it `uloc_toLegacyType` answers the tag back and the option
    // silently does nothing. 20 KB.
    if formats || surfaces.collator {
        want("timezoneTypes.res");
    }
    // The rest is per surface, which is the half no engine can do: the API
    // table is the whole surface, so a program that never writes
    // `Intl.PluralRules` is not carrying CLDR's rules for 224 languages.
    // The plural rules, for every surface rather than for `Intl.PluralRules`.
    // A compact number, a currency written long and every relative time pick a
    // form by plural category, and `ureldatefmt_open` fails outright without
    // them. 38 KB for the pair.
    if formats {
        want("plurals.res");
        want("pluralRanges.res");
    }
    if surfaces.datetime {
        want("zoneinfo64.res");
        want("metaZones.res");
        want("windowsZones.res");
        want("dayPeriods.res");
    }
    if surfaces.zone {
        want("zoneinfo64.res");
        want("metaZones.res");
    }
    // `units.res` is what a measure-unit *identifier* is parsed against, so
    // it is needed before any locale's unit names are: without it
    // `unit/year` is not a stem ICU reads at all and the skeleton fails to
    // open. A duration names ten of them whatever the program wrote, which is
    // why this is not only the number surface's question.
    if (surfaces.number && needs.unit) || surfaces.duration {
        want("units.res");
        want("grammaticalFeatures.res");
    }
    // Not only where a currency was written, for the reason `curr/` is not.
    if formats {
        want("currencyNumericCodes.res");
    }
    // The currency metadata, which is a bundle in the `curr/` tree rather than
    // a locale in it and so is reached by neither of the rules below. It holds
    // the fraction digits every currency amount is rounded to, so without it
    // `ucurr_getDefaultFractionDigits` fails and every currency format failed
    // at `format` with an error naming no resource. 3 KB.
    if needs.currency {
        want("curr/supplementalData.res");
    }
    if surfaces.list || surfaces.duration {
        want("genderList.res");
    }
    // What `Intl.Locale` reads, which is about tags rather than about any
    // locale's own bundle: the likely-subtag table is `maximize` and
    // `minimize`, and without it both answer the tag they were given.
    if surfaces.locale {
        want("likelySubtags.res");
        want("keyTypeData.res");
        want("metadata.res");
    }
    // Which directories the surfaces reach into. A locale's own bundle is
    // always one of them; the rest are packages ICU keeps apart, and each is
    // here only because a surface named it.
    // `curr/` for every surface and not only for numbers. Every formatter ICU
    // builds has a number format inside it, and that reads the locale's
    // currency bundle whatever it is formatting: without it a decimal format
    // fails at `format` and `udat_open` fails outright, both with an error
    // that names no resource.
    let mut dirs: Vec<&str> = if formats { vec!["", "curr/"] } else { Vec::new() };
    // Every unit a duration names is a measure, so it reaches the whole of
    // `unit/` rather than the one a call wrote: the ten are fixed by the
    // standard rather than by the program.
    if (surfaces.number && needs.unit) || surfaces.duration {
        dirs.push("unit/");
    }
    // `supportedValuesOf("collation")` reads the collation package's own list
    // whether or not the program builds a collator, which is the one place
    // that member reaches past every surface it wrote.
    if surfaces.collator || surfaces.supported {
        dirs.push("coll/");
    }
    if surfaces.segmenter || surfaces.shaping {
        dirs.push("brkitr/");
    }
    if surfaces.zone && !surfaces.datetime {
        dirs.push("zone/");
    }
    if surfaces.datetime {
        dirs.push("zone/");
        // The rule-based number formats, which a date reaches through a
        // pattern rather than through a number: `ja`'s Japanese calendar
        // writes the first year of an era as 元年, which is a spellout rule in
        // `rbnf/ja.res`, and `udat_open` fails outright without it.
        dirs.push("rbnf/");
        // A generic zone name falls back to the region's own display name
        // where the metazone has none: `timeZoneName: "shortGeneric"` for
        // Europe/Berlin is `Germany Time` in node and was `DE Time` here,
        // which is the code standing in for a name the slice did not carry.
        dirs.push("region/");
    }
    if surfaces.display {
        dirs.push("lang/");
        dirs.push("region/");
    }
    let every = needs.dynamic;
    // The locales, resolved before anything is selected. A tag reaches its
    // truncation parents, its `%%Parent` and whatever it is an alias for, and
    // all three have to reach the *other* directories too: `nb` has no
    // `coll/nb.res` and sorts through `coll/no.res`, which no rule over the
    // tag as written would have found.
    let mut stems: BTreeSet<String> = BTreeSet::new();
    if !every {
        let wanted: BTreeSet<String> =
            all.iter()
                .filter(|i| !i.contains('/'))
                .filter(|i| {
                    // The tag as written and nothing else. Resource fallback
                    // goes up and never down, so `de` needs `root` and not
                    // `de_DE`, and the closure adds the parents: taking every
                    // tag the written one is a prefix of kept 245 English
                    // currency bundles for a program that wrote `en`.
                    //
                    // A variant bundle is the one exception and is in the
                    // closure rather than beside it, because it has parents of
                    // its own: `ja_JP@calendar=japanese` reads
                    // `ja_JP_TRADITIONAL.res`, which is nothing without them.
                    i.strip_suffix(".res").is_some_and(|stem| {
                        needs.locales.contains(stem)
                            || variant_bases(stem).any(|b| needs.locales.contains(b))
                    })
                })
                .cloned()
                .collect();
        for name in pkg.closure(&wanted) {
            if let Some(stem) = name.strip_suffix(".res")
                && !stem.contains('/')
            {
                stems.insert(stem.to_string());
            }
        }
    }
    let brkitr_dicts = surfaces.segmenter
        || every
        || stems.iter().any(|s| {
            matches!(s.split('_').next(), Some("ja" | "zh" | "ko" | "th" | "km" | "lo" | "my"))
        });
    if surfaces.shaping && brkitr_dicts {
        out.insert("nfkc.nrm".to_string());
    }
    for item in all {
        let (dir, base) = match item.rsplit_once('/') {
            Some((d, b)) => (format!("{d}/"), b.to_string()),
            None => (String::new(), item.clone()),
        };
        if !dirs.iter().any(|d| *d == dir) {
            continue;
        }
        if !base.ends_with(".res") {
            // A dictionary the break iterator loads by name rather than by
            // locale: there is no `brkitr/ja.res` behind Japanese word
            // breaking, there is `brkitr/cjdict.dict`. Skia's `SkUnicode`
            // needs only the rule `.brk` files for bidi/grapheme/word/line
            // breaks, not the ~3 MB of CJK/SEA `.dict` files unless
            // `Intl.Segmenter` or a CJK/SEA locale is requested. And
            // `coll/ucadata.icu` is the table every collator reads, which
            // `coll/root.res` names as a dependency and the closure would
            // find anyway.
            if dir == "brkitr/" && base.ends_with(".dict") && !brkitr_dicts {
                continue;
            }
            if !dir.is_empty() {
                out.insert(item.clone());
            }
            continue;
        }
        let stem = &base[..base.len() - 4];
        // Every locale's own bundle where the program asks which are
        // supported, because that answer is about the package rather than
        // about a formatter and a narrower slice would answer differently
        // from node.
        // `supportedLocalesOf` asks which locales the package carries, and it
        // asks it of each surface's own directory, so a slice that thinned any
        // of them would answer differently from node.
        if every || stem == "root" || stem == "pool" || stem == "res_index" || surfaces.supported
        {
            out.insert(item.clone());
            continue;
        }
        if stems.contains(stem) || variant_bases(stem).any(|b| stems.contains(b)) {
            out.insert(item.clone());
        }
    }
    out
}

/// The locales a variant bundle is a variant of.
///
/// ICU keeps a handful of bundles whose name is a locale plus an uppercase
/// variant and reaches them by a rule no tag spells: `ja_JP@calendar=japanese`
/// reads `ja_JP_TRADITIONAL.res` and not `ja_JP.res`, so a Japanese program
/// asking for its own calendar failed at construction with an error naming no
/// resource. There are seven in the whole package, and each is kept where the
/// locale it is a variant of is.
///
/// A variant segment is empty or four or more capitals, which is what tells
/// `de__PHONEBOOK` and `en_US_POSIX` from `en_GB` and `sr_Latn`: the fallback
/// goes up and never down, so a region or a script must not be stripped.
fn variant_bases(stem: &str) -> impl Iterator<Item = &str> {
    let mut at = Some(stem);
    std::iter::from_fn(move || {
        let (base, last) = at?.rsplit_once('_')?;
        let variant = last.is_empty()
            || (last.len() >= 4 && last.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
        if !variant {
            at = None;
            return None;
        }
        at = Some(base);
        Some(base)
    })
}

/// Which of the eight surfaces a program reached, read off the module it
/// emitted.
///
/// The API table is the whole surface, so this is exact rather than a
/// guess: a program that never writes `Intl.Collator` emits no call to one,
/// and the hundred collation bundles are not its to carry.
#[derive(Default, Clone, Copy)]
pub struct Surfaces {
    pub number: bool,
    pub list: bool,
    pub plural: bool,
    pub collator: bool,
    pub relative: bool,
    pub display: bool,
    pub datetime: bool,
    pub segmenter: bool,
    /// `Intl.DurationFormat`, which reaches two packages at once: every one of
    /// its ten units is a measure the `unit/` tree names, and what joins them
    /// is the unit list format the `list` surface reads.
    pub duration: bool,
    /// `Intl.Locale`, which formats nothing and so reads no locale's bundle at
    /// all: what it needs is the supplemental data CLDR keeps about tags
    /// themselves, which `maximize` and `minimize` are.
    pub locale: bool,
    /// `supportedLocalesOf`, which is the one member whose answer is about the
    /// package rather than about a formatter: it reports whether ICU carries a
    /// locale's own data, so a slice narrower than every locale would answer
    /// differently from node. A program that asks carries them all.
    pub supported: bool,
    /// `String.prototype.normalize`, which is not an `Intl` surface and needs
    /// the package all the same: NFC and NFD are compiled into the library and
    /// NFKC and NFKD are a table in it. A program that only normalises carries
    /// `nfkc.nrm` and no locale's bundle at all.
    pub normalize: bool,
    /// `Date.prototype.toString`, which is not an `Intl` surface either and
    /// ends in the zone's English name. It reads the zone tables and one
    /// locale's names for them, and none of what formatting a date reaches.
    pub zone: bool,
    /// Canvas 2D's text, which is not an `Intl` surface and reaches the
    /// package all the same: Skia shapes through HarfBuzz and asks
    /// `SkUnicode` for the bidi runs and the breaks, which are ICU's `ubidi`
    /// and `ubrk`.
    ///
    /// The trigger is making the context rather than drawing a string,
    /// because the shim is opened with `RTLD_NOW`: every symbol it names has
    /// to resolve then, whether or not the program goes on to draw text.
    pub shaping: bool,
}

impl Surfaces {
    pub fn of(ir: &str) -> Surfaces {
        let has = |n: &str| ir.contains(n);
        Surfaces {
            number: has("@ts_intl_number") || has("@ts_elem_number_format"),
            list: has("@ts_intl_list") || has("@ts_elem_list_format"),
            plural: has("@ts_intl_plural") || has("@ts_elem_plural_rules"),
            collator: has("@ts_intl_collator")
                || has("@ts_elem_collator")
                || has("@ts_intl_locale_collations"),
            relative: has("@ts_intl_reltime") || has("@ts_elem_relative_format"),
            display: has("@ts_intl_display") || has("@ts_elem_display_names"),
            datetime: has("@ts_intl_datetime") || has("@ts_elem_date_time_format"),
            segmenter: has("@ts_intl_segment") || has("@ts_elem_segment"),
            duration: has("@ts_intl_duration") || has("@ts_elem_duration_format"),
            locale: has("@ts_intl_locale_") || has("@ts_elem_locale"),
            // `supportedValuesOf` is the same question one rung up: it
            // enumerates what the package has rather than what a formatter
            // does, so a program that writes it carries the whole of it.
            supported: has("_supported_one")
                || has("_supported_many")
                || has("@ts_intl_supported_values"),
            normalize: has("@ts_str_normalize"),
            zone: has("@ts_intl_zone") || has("@ts_intl_locale_time_zones"),
            shaping: has("@ts_canvas_"),
        }
    }

    pub fn any(&self) -> bool {
        self.supported
            || self.number
            || self.list
            || self.plural
            || self.collator
            || self.relative
            || self.display
            || self.datetime
            || self.segmenter
            || self.duration
            || self.locale
            || self.normalize
            || self.zone
            || self.shaping
    }
}

/// The locale the machine compiling is set to.
///
/// `new Intl.NumberFormat()` with no tag formats in the host's locale, and
/// which host that is, is the *build* machine here rather than the running
/// one. That is a named divergence and it is the price of settling the data
/// before the program runs: a binary built where `LANG=de_DE` and run where
/// `LANG=ja_JP` formats as the slice it carries. `--icu=ja` is how a program
/// that means to travel says so.
pub fn host_locale() -> String {
    for key in ["LC_ALL", "LC_NUMERIC", "LANG"] {
        if let Some(v) = std::env::var_os(key) {
            let v = v.to_string_lossy().to_string();
            let tag = v.split('.').next().unwrap_or("").split('@').next().unwrap_or("");
            if !tag.is_empty() && tag != "C" && tag != "POSIX" {
                return tag.to_string();
            }
        }
    }
    "en_US".to_string()
}

/// What `--icu` asked for.
#[derive(Debug, Default)]
pub enum IcuSlice {
    /// The locales the program writes, which is the default and is what makes
    /// a formatting program small.
    #[default]
    Reached,
    /// A set named at the command line, for a program whose tag arrives in a
    /// request rather than in its source.
    Named(Vec<String>),
    /// Every locale ICU carries.
    Full,
}
