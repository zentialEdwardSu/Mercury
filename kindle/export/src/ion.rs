use crate::{err, Result};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub enum Value {
    Null,
    Int(i64),
    Num(f64),
    Text(String),
    Sym(u64),
    Blob(Vec<u8>),
    List(Vec<Value>),
    Struct(BTreeMap<u64, Value>),
    Annot(Vec<u64>, Box<Value>),
    Bool(bool),
}
impl Value {
    pub fn get(&self, k: u64) -> Option<&Value> {
        if let Self::Struct(m) = self {
            m.get(&k)
        } else {
            None
        }
    }
    pub fn list(&self) -> Result<&[Value]> {
        if let Self::List(v) = self {
            Ok(v)
        } else {
            Err(err("ION_EXPECTED_LIST"))
        }
    }
    pub fn int(&self) -> Result<i64> {
        if let Self::Int(v) = self {
            Ok(*v)
        } else {
            Err(err("ION_EXPECTED_INT"))
        }
    }
    pub fn num(&self) -> Result<f64> {
        match self {
            Self::Int(v) => Ok(*v as f64),
            Self::Num(v) => Ok(*v),
            _ => Err(err("ION_EXPECTED_NUMBER")),
        }
    }
    pub fn text(&self) -> Result<&str> {
        if let Self::Text(v) = self {
            Ok(v)
        } else {
            Err(err("ION_EXPECTED_TEXT"))
        }
    }
    pub fn blob(&self) -> Result<&[u8]> {
        if let Self::Blob(v) = self {
            Ok(v)
        } else {
            Err(err("ION_EXPECTED_BLOB"))
        }
    }
}
pub fn take<'a>(data: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if n > data.len() {
        return Err(err("ION_TRUNCATED"));
    }
    let (a, b) = data.split_at(n);
    *data = b;
    Ok(a)
}
fn var(data: &mut &[u8]) -> Result<u64> {
    let mut n = 0u64;
    for _ in 0..9 {
        let b = take(data, 1)?[0];
        n = (n << 7) | (b & 127) as u64;
        if b & 128 != 0 {
            return Ok(n);
        }
    }
    Err(err("ION_VARUINT"))
}
fn uint(data: &[u8]) -> Result<u64> {
    if data.len() > 8 {
        return Err(err("ION_INTEGER_RANGE"));
    }
    Ok(data.iter().fold(0, |n, b| (n << 8) | *b as u64))
}
fn decimal(data: &[u8]) -> Result<f64> {
    if data.is_empty() {
        return Ok(0.0);
    }
    let mut rest = data;
    let first = take(&mut rest, 1)?[0];
    let mut exponent = (first & 63) as i32;
    if first & 128 == 0 {
        loop {
            let x = take(&mut rest, 1)?[0];
            exponent = exponent
                .checked_mul(128)
                .and_then(|n| n.checked_add((x & 127) as i32))
                .ok_or_else(|| err("ION_DECIMAL_RANGE"))?;
            if x & 128 != 0 {
                break;
            }
        }
    }
    if first & 64 != 0 {
        exponent = -exponent
    }
    let mut coefficient = 0f64;
    for (i, b) in rest.iter().enumerate() {
        coefficient = coefficient * 256.0 + if i == 0 { (b & 127) as f64 } else { *b as f64 };
    }
    if rest.first().is_some_and(|b| b & 128 != 0) {
        coefficient = -coefficient
    }
    Ok(coefficient * 10f64.powi(exponent))
}
fn value(data: &mut &[u8], depth: usize) -> Result<Value> {
    if depth > 96 {
        return Err(err("ION_DEPTH"));
    }
    let desc = take(data, 1)?[0];
    let typ = desc >> 4;
    let nib = desc & 15;
    if nib == 15 {
        return Ok(Value::Null);
    }
    if typ == 1 {
        return match nib {
            0 => Ok(Value::Bool(false)),
            1 => Ok(Value::Bool(true)),
            _ => Err(err("ION_BOOL")),
        };
    }
    let len = if nib == 14 || (typ == 13 && nib == 1) {
        usize::try_from(var(data)?).map_err(|_| err("ION_LENGTH"))?
    } else {
        nib as usize
    };
    let mut b = take(data, len)?;
    match typ {
        0 => value(data, depth + 1),
        2 | 3 => {
            let x = i64::try_from(uint(b)?).map_err(|_| err("ION_INTEGER_RANGE"))?;
            Ok(Value::Int(if typ == 3 { -x } else { x }))
        }
        4 => Ok(Value::Num(match len {
            0 => 0.0,
            4 => f32::from_be_bytes(b.try_into().unwrap()) as f64,
            8 => f64::from_be_bytes(b.try_into().unwrap()),
            _ => return Err(err("ION_FLOAT")),
        })),
        5 => Ok(Value::Num(decimal(b)?)),
        6 => Ok(Value::Null),
        7 => Ok(Value::Sym(uint(b)?)),
        8 => Ok(Value::Text(
            String::from_utf8(b.to_vec()).map_err(|_| err("ION_UTF8"))?,
        )),
        9 | 10 => Ok(Value::Blob(b.to_vec())),
        11 | 12 => {
            let mut v = Vec::new();
            while !b.is_empty() {
                v.push(value(&mut b, depth + 1)?)
            }
            Ok(Value::List(v))
        }
        13 => {
            let mut map = BTreeMap::new();
            while !b.is_empty() {
                let key = var(&mut b)?;
                if map.insert(key, value(&mut b, depth + 1)?).is_some() {
                    return Err(err("ION_DUPLICATE_FIELD"));
                }
            }
            Ok(Value::Struct(map))
        }
        14 => {
            let n = usize::try_from(var(&mut b)?).map_err(|_| err("ION_LENGTH"))?;
            let mut annotations = take(&mut b, n)?;
            let mut ids = Vec::new();
            while !annotations.is_empty() {
                ids.push(var(&mut annotations)?)
            }
            let v = value(&mut b, depth + 1)?;
            if !b.is_empty() {
                return Err(err("ION_ANNOTATION_TRAILING"));
            }
            Ok(Value::Annot(ids, Box::new(v)))
        }
        _ => Err(err("ION_TYPE")),
    }
}
pub fn parse(mut data: &[u8]) -> Result<Value> {
    if !data.starts_with(&[0xe0, 1, 0, 0xea]) {
        return Err(err("ION_SIGNATURE"));
    }
    data = &data[4..];
    let v = value(&mut data, 0)?;
    if !data.is_empty() {
        return Err(err("ION_TRAILING"));
    }
    Ok(v)
}
