//! Definitions of the internal Instruments a Project plays.

use crate::score_yaml::import::inspect_definition;
use riffra_catalog::instrument::{BuiltInInstrumentCatalog, definition_path};
use riffra_core::InternalInstrumentResource;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Inspector<'a> = Box<dyn Fn(&Path) -> Result<Value, String> + 'a>;

/// Resolves internal Instrument definitions and inspects each of them at most once.
pub struct InstrumentDefinitions<'a> {
    catalog: &'a BuiltInInstrumentCatalog,
    data_root: &'a Path,
    inspector: Inspector<'a>,
    inspected: RefCell<BTreeMap<PathBuf, Rc<Parameters>>>,
}

impl<'a> InstrumentDefinitions<'a> {
    /// Reads definitions from the catalog and Data Root, and inspects them with `sonalloy`.
    pub fn new(
        catalog: &'a BuiltInInstrumentCatalog,
        data_root: &'a Path,
        sonalloy: &'a Path,
    ) -> Self {
        Self::with_inspector(
            catalog,
            data_root,
            Box::new(|definition| inspect_definition(sonalloy, definition)),
        )
    }

    pub(crate) fn with_inspector(
        catalog: &'a BuiltInInstrumentCatalog,
        data_root: &'a Path,
        inspector: Inspector<'a>,
    ) -> Self {
        Self {
            catalog,
            data_root,
            inspector,
            inspected: RefCell::default(),
        }
    }

    pub(crate) fn path(&self, resource: &InternalInstrumentResource) -> Result<PathBuf, String> {
        definition_path(resource, self.catalog, self.data_root)
    }

    pub(crate) fn parameters(
        &self,
        resource: &InternalInstrumentResource,
    ) -> Result<Rc<Parameters>, String> {
        let path = self.path(resource)?;
        if let Some(parameters) = self.inspected.borrow().get(&path) {
            return Ok(Rc::clone(parameters));
        }
        let parameters = Rc::new(Parameters::read(&(self.inspector)(&path)?)?);
        self.inspected
            .borrow_mut()
            .insert(path, Rc::clone(&parameters));
        Ok(parameters)
    }
}

/// The parameters one Instrument definition exposes.
pub(crate) struct Parameters(BTreeMap<String, Parameter>);

#[derive(Clone, Copy)]
pub(crate) struct Parameter {
    pub(crate) default: f32,
    pub(crate) scale: Scale,
}

/// How a parameter moves between two values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Scale {
    Linear,
    Log2,
}

impl Parameters {
    fn read(report: &Value) -> Result<Self, String> {
        report["parameters"]
            .as_array()
            .ok_or("instrument inspection has no parameters")?
            .iter()
            .map(|parameter| {
                let id = parameter["id"]
                    .as_str()
                    .ok_or("instrument parameter has no id")?;
                let default = parameter["default"]
                    .as_f64()
                    .ok_or_else(|| format!("instrument parameter '{id}' has no default"))?;
                let scale = match parameter["scale"].as_str() {
                    Some("linear" | "linear_unbounded") => Scale::Linear,
                    Some("log2") => Scale::Log2,
                    _ => return Err(format!("instrument parameter '{id}' has an unknown scale")),
                };
                Ok((
                    id.to_owned(),
                    Parameter {
                        default: default as f32,
                        scale,
                    },
                ))
            })
            .collect::<Result<_, String>>()
            .map(Self)
    }

    pub(crate) fn get(&self, id: &str) -> Result<Parameter, String> {
        self.0
            .get(id)
            .copied()
            .ok_or_else(|| format!("unknown instrument parameter '{id}'"))
    }
}
