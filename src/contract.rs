use crate::{capture, Diagnostic};
use serde_yaml::{Mapping, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

pub(crate) struct Contract {
    file: String,
    side: &'static str,
    root: Value,
}

impl Contract {
    pub(crate) fn load(path: &Path, side: &'static str) -> Result<Self, Diagnostic> {
        let mut contract = Self {
            file: path.display().to_string(),
            side,
            root: Value::Null,
        };
        let input = fs::read_to_string(path)
            .map_err(|error| contract.error("#", format!("Could not read contract: {error}")))?;
        contract.root = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            let json: serde_json::Value = serde_json::from_str(&input).map_err(|error| {
                let mut diagnostic = contract.error("#", format!("Could not parse JSON: {error}"));
                diagnostic.line = Some(error.line());
                diagnostic.column = Some(error.column());
                diagnostic
            })?;
            serde_yaml::to_value(json).map_err(|error| contract.error("#", error.to_string()))?
        } else {
            serde_yaml::from_str(&input).map_err(|error| {
                let mut diagnostic = contract.error("#", format!("Could not parse YAML: {error}"));
                if let Some(location) = error.location() {
                    diagnostic.line = Some(location.line());
                    diagnostic.column = Some(location.column());
                }
                diagnostic
            })?
        };
        let root = Node {
            contract: &contract,
            value: &contract.root,
            location: "#".into(),
        };
        let version = root.required_string("openapi")?;
        if !is_supported(version) {
            return Err(contract.error(
                "#/openapi",
                format!("Unsupported OpenAPI version `{version}`; expected 3.0.x"),
            ));
        }
        let paths = root
            .field("paths")
            .ok_or_else(|| contract.error("#/paths", "Missing paths object"))?;
        for key in paths.object()?.keys() {
            if !key
                .as_str()
                .is_some_and(|key| key.starts_with('/') || key.starts_with("x-"))
            {
                return Err(paths.error(
                    "Expected path keys beginning with / or extension keys beginning with x-",
                ));
            }
        }
        Ok(contract)
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &str> {
        self.root["paths"]
            .as_mapping()
            .expect("validated paths")
            .keys()
            .map(|key| key.as_str().expect("validated path key"))
            .filter(|key| key.starts_with('/'))
    }

    pub(crate) fn path_item(
        &self,
        path: &str,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<Option<PathItem<'_>>> {
        let Some(value) = self.root["paths"].get(path) else {
            return Some(None);
        };
        let node = Node {
            contract: self,
            value,
            location: format!("#/paths/{}", escape(path)),
        };
        capture(node.chain(), diagnostics).map(|chain| Some(PathItem(chain)))
    }

    fn error(&self, location: &str, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            file: self.file.clone(),
            side: self.side,
            location: location.into(),
            line: None,
            column: None,
            message: message.into(),
        }
    }
}

fn is_supported(version: &str) -> bool {
    version
        .strip_prefix("3.0.")
        .is_some_and(|patch| !patch.is_empty() && patch.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(crate) struct PathItem<'a>(Vec<Node<'a>>);

impl<'a> PathItem<'a> {
    pub(crate) fn field(&self, key: &str) -> Result<Option<Node<'a>>, Diagnostic> {
        let mut definitions = self.0.iter().filter_map(|node| node.field(key));
        let first = definitions.next();
        if let Some(duplicate) = definitions.next() {
            return Err(duplicate.error(format!("Conflicting Path Item definitions for `{key}`")));
        }
        Ok(first)
    }
}

#[derive(Clone)]
pub(crate) struct Node<'a> {
    contract: &'a Contract,
    value: &'a Value,
    location: String,
}

impl<'a> Node<'a> {
    pub(crate) fn error(&self, message: impl Into<String>) -> Diagnostic {
        self.contract.error(&self.location, message)
    }

    pub(crate) fn field(&self, key: &str) -> Option<Self> {
        self.value
            .as_mapping()?
            .get(key)
            .map(|value| self.child(key, value))
    }

    fn child(&self, key: &str, value: &'a Value) -> Self {
        Self {
            contract: self.contract,
            value,
            location: format!("{}/{}", self.location, escape(key)),
        }
    }

    pub(crate) fn object(&self) -> Result<&'a Mapping, Diagnostic> {
        self.value
            .as_mapping()
            .ok_or_else(|| self.error("Expected an object"))
    }

    pub(crate) fn required_string(&self, key: &str) -> Result<&'a str, Diagnostic> {
        self.object()?;
        self.field(key)
            .and_then(|node| node.value.as_str())
            .ok_or_else(|| {
                self.contract.error(
                    &format!("{}/{}", self.location, escape(key)),
                    "Expected a string",
                )
            })
    }

    pub(crate) fn flag(&self, key: &str) -> Result<bool, Diagnostic> {
        match self.field(key) {
            Some(node) => node
                .value
                .as_bool()
                .ok_or_else(|| node.error("Expected a boolean")),
            None => Ok(false),
        }
    }

    pub(crate) fn elements(&self) -> Result<Vec<Self>, Diagnostic> {
        let sequence = self
            .value
            .as_sequence()
            .ok_or_else(|| self.error("Expected an array"))?;
        Ok(sequence
            .iter()
            .enumerate()
            .map(|(index, value)| self.child(&index.to_string(), value))
            .collect())
    }

    pub(crate) fn resolve(self) -> Result<Self, Diagnostic> {
        Ok(self.chain()?.pop().expect("nonempty reference chain"))
    }

    fn chain(self) -> Result<Vec<Self>, Diagnostic> {
        let mut nodes = Vec::new();
        let mut visited = BTreeSet::new();
        let mut node = self;
        loop {
            node.object()?;
            visited.insert(node.location.clone());
            let reference = node.field("$ref");
            nodes.push(node);
            let Some(reference) = reference else {
                return Ok(nodes);
            };
            let target = reference
                .value
                .as_str()
                .ok_or_else(|| reference.error("Expected a reference string"))?;
            node = reference.follow(target)?;
            if visited.contains(&node.location) {
                return Err(reference.error(format!("Cyclic reference `{target}`")));
            }
        }
    }

    fn follow(&self, target: &str) -> Result<Self, Diagnostic> {
        let fragment = target
            .strip_prefix('#')
            .ok_or_else(|| self.error(format!("External reference `{target}` is not supported")))?;
        let pointer = decode_fragment(fragment)
            .ok_or_else(|| self.error(format!("Invalid URI fragment in reference `{target}`")))?;
        let mut node = Self {
            contract: self.contract,
            value: &self.contract.root,
            location: "#".into(),
        };
        if pointer.is_empty() {
            return Ok(node);
        }
        let segments = pointer
            .strip_prefix('/')
            .ok_or_else(|| self.error(format!("Invalid JSON Pointer in reference `{target}`")))?;
        for segment in segments.split('/') {
            let key = unescape(segment).ok_or_else(|| {
                self.error(format!(
                    "Invalid JSON Pointer escape in reference `{target}`"
                ))
            })?;
            let value = match node.value {
                Value::Mapping(map) => map.get(key.as_str()),
                Value::Sequence(items) => parse_index(&key).and_then(|index| items.get(index)),
                _ => None,
            };
            node = node.child(
                &key,
                value.ok_or_else(|| self.error(format!("Reference `{target}` was not found")))?,
            );
        }
        Ok(node)
    }

    pub(crate) fn required_fields(self) -> Result<Option<BTreeSet<&'a str>>, Diagnostic> {
        let schema = self.resolve()?;
        let schema_type = schema
            .field("type")
            .map(|node| {
                node.value
                    .as_str()
                    .ok_or_else(|| node.error("Expected a schema type string"))
            })
            .transpose()?;
        if schema_type.is_some_and(|kind| kind != "object") {
            return Ok(None);
        }
        for keyword in ["allOf", "oneOf", "anyOf", "not"] {
            if let Some(composition) = schema.field(keyword) {
                return Err(composition.error(format!(
                    "Cannot evaluate root JSON body properties with `{keyword}`"
                )));
            }
        }
        let required = schema.field("required");
        let properties = schema.field("properties");
        if let Some(properties) = &properties {
            properties.object()?;
        }
        if schema_type.is_none() && required.is_none() && properties.is_none() {
            return Ok(None);
        }
        let mut fields = BTreeSet::new();
        if let Some(required) = required {
            for field in required.elements()? {
                let name = field
                    .value
                    .as_str()
                    .ok_or_else(|| field.error("Expected a required property name"))?;
                fields.insert(name);
            }
        }
        Ok(Some(fields))
    }
}

fn parse_index(key: &str) -> Option<usize> {
    if key.is_empty()
        || (key.len() > 1 && key.starts_with('0'))
        || !key.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    key.parse().ok()
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn unescape(segment: &str) -> Option<String> {
    let mut result = String::new();
    let mut chars = segment.chars();
    while let Some(ch) = chars.next() {
        result.push(match ch {
            '~' => match chars.next()? {
                '0' => '~',
                '1' => '/',
                _ => return None,
            },
            other => other,
        });
    }
    Some(result)
}

fn decode_fragment(fragment: &str) -> Option<String> {
    let mut decoded = Vec::new();
    let mut bytes = fragment.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}
