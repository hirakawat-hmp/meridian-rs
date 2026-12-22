//! Writes a dataset as xarray does: netCDF 3 with 64-bit offsets, and text as rows of characters.

/// The names along a dimension.
pub(super) enum Labels {
    Names(Vec<String>),
    /// 0, 1, 2 and so on, this many.
    Numbers(usize),
}

impl Labels {
    pub fn len(&self) -> usize {
        match self {
            Labels::Names(names) => names.len(),
            Labels::Numbers(n) => *n,
        }
    }
}

pub(super) struct Variable {
    pub name: String,
    pub dims: Vec<&'static str>,
    pub values: Vec<f64>,
}

const DIMENSIONS: u32 = 0x0A;
const VARIABLES: u32 = 0x0B;
const ATTRIBUTES: u32 = 0x0C;
const CHAR: u32 = 2;
const INT: u32 = 4;
const DOUBLE: u32 = 6;

/// Numbers are big-endian, and everything takes a multiple of 4 bytes.
fn push(out: &mut Vec<u8>, number: usize) {
    out.extend((number as u32).to_be_bytes());
}

fn pad(out: &mut Vec<u8>) {
    out.resize(out.len().next_multiple_of(4), 0);
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    push(out, text.len());
    out.extend(text.as_bytes());
    pad(out);
}

/// Every dimension of the variables must be in `dims`, and none may be empty.
pub(super) fn write(dims: &[(&'static str, Labels)], variables: &[Variable]) -> Vec<u8> {
    let mut lengths: Vec<(String, usize)> = dims.iter().map(|(d, l)| (d.to_string(), l.len())).collect();
    let mut header = vec![];
    let mut data: Vec<Vec<u8>> = vec![];
    let mut add = |name: &str, shape: &[usize], kind: u32, mut bytes: Vec<u8>| {
        push_text(&mut header, name);
        push(&mut header, shape.len());
        shape.iter().for_each(|d| push(&mut header, *d));
        if kind == CHAR {
            header.extend([ATTRIBUTES, 1].map(u32::to_be_bytes).concat());
            push_text(&mut header, "_Encoding");
            header.extend(CHAR.to_be_bytes());
            push_text(&mut header, "utf-8");
        } else {
            header.extend([0; 8]);
        }
        header.extend(kind.to_be_bytes());
        pad(&mut bytes);
        push(&mut header, bytes.len());
        // Where the data starts, once that is known.
        let place = header.len();
        header.extend([0; 8]);
        data.push(bytes);
        place
    };
    let mut places = vec![];
    for (i, (name, labels)) in dims.iter().enumerate() {
        places.push(match labels {
            Labels::Numbers(n) => add(name, &[i], INT, (0..*n as u32).flat_map(u32::to_be_bytes).collect()),
            Labels::Names(names) => {
                let width = names.iter().map(String::len).max().unwrap_or(0).max(1);
                let mut text = vec![0; width * names.len()];
                text.chunks_mut(width)
                    .zip(names)
                    .for_each(|(t, n)| t[..n.len()].copy_from_slice(n.as_bytes()));
                lengths.push((format!("{name}_characters"), width));
                add(name, &[i, lengths.len() - 1], CHAR, text)
            }
        });
    }
    for v in variables {
        let position = |d: &&str| dims.iter().position(|(name, _)| name == d).expect("a known dimension");
        let shape: Vec<usize> = v.dims.iter().map(position).collect();
        places.push(add(&v.name, &shape, DOUBLE, v.values.iter().flat_map(|x| x.to_be_bytes()).collect()));
    }

    let mut out = b"CDF\x02\0\0\0\0".to_vec();
    out.extend(DIMENSIONS.to_be_bytes());
    push(&mut out, lengths.len());
    for (name, length) in &lengths {
        push_text(&mut out, name);
        push(&mut out, *length);
    }
    out.extend([0; 8]);
    out.extend(VARIABLES.to_be_bytes());
    push(&mut out, data.len());
    let mut start = out.len() + header.len();
    for (place, bytes) in places.iter().zip(&data) {
        header[*place..place + 8].copy_from_slice(&(start as u64).to_be_bytes());
        start += bytes.len();
    }
    out.extend(header);
    data.iter().for_each(|bytes| out.extend(bytes));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// That xarray reads all of it is for `reference/export.py` to check.
    #[test]
    fn data_are_where_the_header_says() {
        let names = Labels::Names(vec!["a".into(), "東".into()]);
        let values = vec![1.5, f64::NAN];
        let out = write(&[("geo", names)], &[Variable { name: "x".into(), dims: vec!["geo"], values }]);
        assert!(out.starts_with(b"CDF\x02\0\0\0\0\0\0\0\x0a\0\0\0\x02\0\0\0\x03geo\0\0\0\0\x02"));
        // Names of 3 bytes each, padded to 8 for both, and then the numbers.
        let data =
            [b"a\0\0".as_slice(), "東".as_bytes(), &[0; 2], &1.5f64.to_be_bytes(), &f64::NAN.to_be_bytes()];
        assert!(out.ends_with(&data.concat()));
        // The header ends with where they start.
        let start = out.len() - 16;
        assert!(out[..start - 8].ends_with(&(start as u64).to_be_bytes()));
    }
}
