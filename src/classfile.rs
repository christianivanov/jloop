//! A minimal class-file reader: the constant pool, the class name, the superclass and the
//! interfaces. That is all the dependency graph needs.

use anyhow::{Result, bail};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo {
    /// Internal name, e.g. `com/x/Foo$Bar`.
    pub name: String,
    pub super_name: Option<String>,
    pub interfaces: Vec<String>,
    /// Every Utf8 constant: class names, descriptors, signatures, annotation types, string
    /// literals...
    pub strings: Vec<String>,
}

enum Constant {
    Utf8(String),
    Class(u16),
    Other,
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&end| end <= self.bytes.len());
        let Some(end) = end else {
            bail!("truncated class file");
        };
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

pub fn parse(bytes: &[u8]) -> Result<ClassInfo> {
    let mut r = Reader { bytes, pos: 0 };
    if r.u32()? != 0xCAFE_BABE {
        bail!("not a class file");
    }
    let _minor = r.u16()?;
    let _major = r.u16()?;
    let count = r.u16()? as usize;
    // Index 0 is unused; long and double take two slots.
    let mut pool: Vec<Constant> = Vec::with_capacity(count);
    pool.push(Constant::Other);
    while pool.len() < count {
        let tag = r.u8()?;
        match tag {
            1 => {
                let len = r.u16()? as usize;
                // Modified UTF-8: close enough to UTF-8 for names and descriptors.
                pool.push(Constant::Utf8(
                    String::from_utf8_lossy(r.take(len)?).into_owned(),
                ));
            }
            7 => pool.push(Constant::Class(r.u16()?)),
            3 | 4 => {
                r.take(4)?;
                pool.push(Constant::Other);
            }
            5 | 6 => {
                r.take(8)?;
                pool.push(Constant::Other);
                pool.push(Constant::Other);
            }
            8 | 16 | 19 | 20 => {
                r.take(2)?;
                pool.push(Constant::Other);
            }
            15 => {
                r.take(3)?;
                pool.push(Constant::Other);
            }
            9..=12 | 17 | 18 => {
                r.take(4)?;
                pool.push(Constant::Other);
            }
            other => bail!("unknown constant pool tag {other}"),
        }
    }
    let class_name = |index: u16| -> Result<String> {
        match pool.get(index as usize) {
            Some(Constant::Class(name)) => match pool.get(*name as usize) {
                Some(Constant::Utf8(s)) => Ok(s.clone()),
                _ => bail!("bad class name at constant {name}"),
            },
            _ => bail!("constant {index} is not a class"),
        }
    };
    let _access = r.u16()?;
    let name = class_name(r.u16()?)?;
    let super_index = r.u16()?;
    let super_name = if super_index == 0 {
        None
    } else {
        Some(class_name(super_index)?)
    };
    let interface_count = r.u16()?;
    let mut interfaces = Vec::with_capacity(interface_count as usize);
    for _ in 0..interface_count {
        interfaces.push(class_name(r.u16()?)?);
    }
    let strings = pool
        .into_iter()
        .filter_map(|c| match c {
            Constant::Utf8(s) => Some(s),
            _ => None,
        })
        .collect();
    Ok(ClassInfo {
        name,
        super_name,
        interfaces,
        strings,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Builds a class file by hand: enough to test the reader without a JDK.
    pub fn class_bytes(
        name: &str,
        super_name: &str,
        interfaces: &[&str],
        extra: &[&str],
    ) -> Vec<u8> {
        let mut pool: Vec<Vec<u8>> = Vec::new();
        let utf8 = |pool: &mut Vec<Vec<u8>>, s: &str| -> u16 {
            let mut e = vec![1];
            e.extend((s.len() as u16).to_be_bytes());
            e.extend(s.as_bytes());
            pool.push(e);
            pool.len() as u16
        };
        let class = |pool: &mut Vec<Vec<u8>>, s: &str| -> u16 {
            let n = utf8(pool, s);
            let mut e = vec![7];
            e.extend(n.to_be_bytes());
            pool.push(e);
            pool.len() as u16
        };
        let this = class(&mut pool, name);
        let sup = class(&mut pool, super_name);
        let ifaces: Vec<u16> = interfaces.iter().map(|i| class(&mut pool, i)).collect();
        // A long, to check the two-slot rule, then the extra strings.
        pool.push([vec![5], vec![0; 8]].concat());
        pool.push(vec![]); // the phantom second slot
        for s in extra {
            utf8(&mut pool, s);
        }
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 61];
        out.extend(((pool.len() + 1) as u16).to_be_bytes());
        for e in &pool {
            out.extend(e);
        }
        out.extend(0x21u16.to_be_bytes());
        out.extend(this.to_be_bytes());
        out.extend(sup.to_be_bytes());
        out.extend((ifaces.len() as u16).to_be_bytes());
        for i in ifaces {
            out.extend(i.to_be_bytes());
        }
        out.extend([0u8; 6]); // no fields, methods or attributes
        out
    }

    #[test]
    fn reads_names_and_strings() {
        let bytes = class_bytes(
            "com/x/Impl",
            "java/lang/Object",
            &["com/x/Api"],
            &["(Lcom/x/Money;)V", "com.x.Plugin"],
        );
        let info = parse(&bytes).unwrap();
        assert_eq!(info.name, "com/x/Impl");
        assert_eq!(info.super_name.as_deref(), Some("java/lang/Object"));
        assert_eq!(info.interfaces, ["com/x/Api"]);
        assert!(info.strings.contains(&"(Lcom/x/Money;)V".to_string()));
        assert!(info.strings.contains(&"com.x.Plugin".to_string()));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"not a class").is_err());
        let bytes = class_bytes("A", "java/lang/Object", &[], &[]);
        assert!(parse(&bytes[..20]).is_err());
    }
}
