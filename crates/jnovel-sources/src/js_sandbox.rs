use boa_engine::property::Attribute;
use boa_engine::{Context, JsValue, Source, js_string};
use jnovel_core::SourceError;

/// Executes a rule `@js:` transform in a pure-Rust sandboxed `boa_engine` context.
/// No filesystem, network, process, or environment APIs are exposed to rule scripts.
pub fn run_js_transform(code: &str, input: &str, loop_limit: u64) -> Result<String, SourceError> {
    let mut context = Context::default();
    context
        .runtime_limits_mut()
        .set_loop_iteration_limit(loop_limit.max(100));
    context.runtime_limits_mut().set_stack_size_limit(512);

    context
        .register_global_property(
            js_string!("__jnovel_input"),
            JsValue::from(js_string!(input)),
            Attribute::READONLY,
        )
        .map_err(|e| SourceError::Internal(format!("js sandbox init failed: {e}")))?;

    let wrapped = format!(
        "(function(r) {{\n{code}\nreturn r === undefined || r === null ? '' : String(r);\n}})(__jnovel_input);"
    );

    let value = context
        .eval(Source::from_bytes(wrapped.as_bytes()))
        .map_err(|e| SourceError::InvalidInput(format!("js transform error: {e}")))?;

    let s = value
        .to_string(&mut context)
        .map_err(|e| SourceError::InvalidInput(format!("js result stringify error: {e}")))?;
    Ok(s.to_std_string_escaped())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_strings_in_pure_rust_boa_sandbox() {
        let out = run_js_transform(
            "r = r.replace(/（第\\d+页）/g, '').trim();",
            "第一章 初见（第1页）",
            10_000,
        )
        .unwrap();
        assert_eq!(out, "第一章 初见");
    }

    #[test]
    fn stops_infinite_loop_with_limit() {
        let res = run_js_transform("while(true){}", "x", 500);
        assert!(res.is_err());
    }
}
