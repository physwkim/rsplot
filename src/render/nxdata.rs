//! NXdata writer, mirroring silx `silx.io.nxdata.save_NXdata` (io/nxdata/write.py)
//! as the plot's Save action uses it for curves and images (actions/io.py).

use std::path::Path;

/// The signal array of an NXdata group, row-major with its shape.
pub enum NxSignal<'a> {
    F32(&'a [f32], &'a [usize]),
    F64(&'a [f64], &'a [usize]),
    U8(&'a [u8], &'a [usize]),
}

/// A dataset of axis values or errors: a scalar or an n-D array.
pub struct NxArray<'a> {
    pub data: &'a [f64],
    pub shape: &'a [usize],
}

/// One axis (silx `axes`, `axes_names`, `axes_long_names`, `axes_errors`).
pub struct NxAxis<'a> {
    pub name: &'a str,
    pub values: NxArray<'a>,
    pub long_name: Option<&'a str>,
    pub errors: Option<NxArray<'a>>,
}

/// The arguments of silx `save_NXdata`.
pub struct NxData<'a> {
    pub signal: NxSignal<'a>,
    pub signal_name: &'a str,
    pub signal_long_name: Option<&'a str>,
    pub signal_errors: Option<NxArray<'a>>,
    pub axes: Vec<NxAxis<'a>>,
    pub title: Option<&'a str>,
    pub interpretation: Option<&'a str>,
}

/// Write `data` as the NXdata group `data0` under `entry` of a new HDF5 file
/// `path` (silx `save_NXdata` with a fresh file), returning the group's name.
///
/// An existing file is refused: silx appends to it in `r+` mode, but
/// `rust-hdf5` 0.2's `open_rw` drops the attributes (`NX_class`, `signal`,
/// `default`, …) of the groups already in the file, which would damage it.
pub fn save_nxdata(path: &Path, entry: &str, data: &NxData<'_>) -> std::io::Result<String> {
    use rust_hdf5::H5File;
    let to_io = |e: rust_hdf5::Hdf5Error| std::io::Error::other(e.to_string());
    if path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "NXdata cannot be appended to an existing HDF5 file",
        ));
    }
    let entry = entry.trim_matches('/');
    let file = H5File::create(path).map_err(to_io)?;
    file.set_attr_string("default", &format!("/{entry}"))
        .map_err(to_io)?;
    let mut parent = file.root_group();
    for part in entry.split('/') {
        parent = parent.create_group(part).map_err(to_io)?;
    }
    parent
        .set_attr_string("NX_class", "NXentry")
        .map_err(to_io)?;

    let name = "data0".to_string();
    let group = parent.create_group(&name).map_err(to_io)?;
    group.set_attr_string("NX_class", "NXdata").map_err(to_io)?;
    group
        .set_attr_string("signal", data.signal_name)
        .map_err(to_io)?;
    if !data.axes.is_empty() {
        let names: Vec<&str> = data.axes.iter().map(|a| a.name).collect();
        group.set_attr_string_array("axes", &names).map_err(to_io)?;
    }
    if let Some(title) = data.title.filter(|t| !t.is_empty()) {
        group.write_vlen_strings("title", &[title]).map_err(to_io)?;
        group.set_attr_string("title", title).map_err(to_io)?;
    }

    let text_attr = |ds: &rust_hdf5::H5Dataset, key: &str, value: &str| -> std::io::Result<()> {
        ds.new_attr::<rust_hdf5::types::VarLenUnicode>()
            .shape(())
            .create(key)
            .and_then(|a| a.write_string(value))
            .map_err(to_io)
    };
    let signal = match &data.signal {
        NxSignal::F32(v, shape) => {
            let ds = group
                .new_dataset::<f32>()
                .shape(*shape)
                .create(data.signal_name)
                .map_err(to_io)?;
            ds.write_raw(v).map_err(to_io)?;
            ds
        }
        NxSignal::F64(v, shape) => {
            let ds = group
                .new_dataset::<f64>()
                .shape(*shape)
                .create(data.signal_name)
                .map_err(to_io)?;
            ds.write_raw(v).map_err(to_io)?;
            ds
        }
        NxSignal::U8(v, shape) => {
            let ds = group
                .new_dataset::<u8>()
                .shape(*shape)
                .create(data.signal_name)
                .map_err(to_io)?;
            ds.write_raw(v).map_err(to_io)?;
            ds
        }
    };
    if let Some(long_name) = data.signal_long_name.filter(|n| !n.is_empty()) {
        text_attr(&signal, "long_name", long_name)?;
    }
    if let Some(interpretation) = data.interpretation.filter(|n| !n.is_empty()) {
        text_attr(&signal, "interpretation", interpretation)?;
    }

    let write_array = |name: &str, array: &NxArray<'_>| -> std::io::Result<rust_hdf5::H5Dataset> {
        let ds = group
            .new_dataset::<f64>()
            .shape(array.shape)
            .create(name)
            .map_err(to_io)?;
        ds.write_raw(array.data).map_err(to_io)?;
        Ok(ds)
    };
    for axis in &data.axes {
        let ds = write_array(axis.name, &axis.values)?;
        if let Some(long_name) = axis.long_name {
            text_attr(&ds, "long_name", long_name)?;
        }
    }
    if let Some(errors) = &data.signal_errors {
        write_array("errors", errors)?;
    }
    for axis in &data.axes {
        if let Some(errors) = &axis.errors {
            write_array(&format!("{}_errors", axis.name), errors)?;
        }
    }
    parent.set_attr_string("default", &name).map_err(to_io)?;
    file.close().map_err(to_io)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_hdf5::H5File;

    fn tmp(name: &str) -> std::path::PathBuf {
        let p =
            std::env::temp_dir().join(format!("rsplot_nxdata_{}_{name}.h5", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn writes_the_silx_layout_and_refuses_an_existing_file() {
        let path = tmp("layout");
        let ys = [1.0f64, 4.0, 9.0];
        let xs = [0.0f64, 1.0, 2.0];
        let make = || NxData {
            signal: NxSignal::F64(&ys, &[3]),
            signal_name: "y",
            signal_long_name: Some("Y label"),
            signal_errors: None,
            axes: vec![NxAxis {
                name: "x",
                values: NxArray {
                    data: &xs,
                    shape: &[3],
                },
                long_name: Some("X label"),
                errors: None,
            }],
            title: Some("T"),
            interpretation: None,
        };
        assert_eq!(save_nxdata(&path, "/entry", &make()).unwrap(), "data0");

        let f = H5File::open(&path).unwrap();
        assert_eq!(f.attr_string("default").unwrap(), "/entry");
        let entry = f.root_group().group("entry").unwrap();
        assert_eq!(entry.attr_string("NX_class").unwrap(), "NXentry");
        assert_eq!(entry.attr_string("default").unwrap(), "data0");
        let g = entry.group("data0").unwrap();
        assert_eq!(g.attr_string("NX_class").unwrap(), "NXdata");
        assert_eq!(g.attr_string("signal").unwrap(), "y");
        let y = f.dataset("entry/data0/y").unwrap();
        assert_eq!(y.read_raw::<f64>().unwrap(), ys);
        assert_eq!(
            y.attr("long_name").unwrap().read_string().unwrap(),
            "Y label"
        );
        let x = f.dataset("entry/data0/x").unwrap();
        assert_eq!(x.read_raw::<f64>().unwrap(), xs);
        assert_eq!(
            save_nxdata(&path, "/entry", &make()).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        let _ = std::fs::remove_file(&path);
    }
}
