use crate::Result;
use jaq_core::{
    Compiler, Ctx, Vars,
    data::JustLut,
    load::{Arena, File, Loader},
    unwrap_valr,
};
use jaq_json::Val;
use serde_json::Value;

pub struct Filter(jaq_core::Filter<JustLut<Val>>);
impl Filter {
    pub fn compile(code: &str) -> Result<Self> {
        let loader = Loader::new(
            jaq_core::defs()
                .chain(jaq_std::defs())
                .chain(jaq_json::defs()),
        );
        let arena = Arena::default();
        let modules = loader
            .load(&arena, File { code, path: () })
            .map_err(|_| "Invalid jq syntax or unsupported module")?;
        let native = jaq_core::funs()
            .chain(jaq_std::funs())
            .chain(jaq_json::funs())
            .filter(|(name, _, _)| !matches!(*name, "env" | "debug" | "stderr"));
        let filter = Compiler::default()
            .with_funs(native)
            .compile(modules)
            .map_err(|_| "Unknown or disabled jq filter")?;
        Ok(Self(filter))
    }
    pub fn apply(&self, input: Value, mut output: impl FnMut(Value) -> Result<()>) -> Result<()> {
        let ctx = Ctx::<JustLut<Val>>::new(&self.0.lut, Vars::new([]));
        for value in self
            .0
            .id
            .run((ctx, serde_json::from_value(input)?))
            .map(unwrap_valr)
        {
            let value = value.map_err(|_| "jq evaluation failed")?;
            output(serde_json::from_str(&value.to_string())?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn restrict_filter_sources() {
        for code in ["env", "$ENV", "include \"file\"; .", "input"] {
            assert!(Filter::compile(code).is_err(), "{code}");
        }
        let mut out = Vec::new();
        Filter::compile(".[] | select(.id > 1) | .id")
            .unwrap()
            .apply(json!([{"id":1},{"id":2}]), |v| {
                out.push(v);
                Ok(())
            })
            .unwrap();
        assert_eq!(out, [json!(2)]);
    }
}
