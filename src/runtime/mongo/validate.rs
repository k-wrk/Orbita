use super::*;

// ============================================================================
// Filter translation (ORM `where` -> BSON)
// ============================================================================

/// BSON query operators recognised inside a filter table.
pub(super) const BSON_OPERATORS: &[&str] = &[
    "$eq",
    "$ne",
    "$gt",
    "$gte",
    "$lt",
    "$lte",
    "$in",
    "$nin",
    "$exists",
    "$regex",
    "$not",
    "$all",
    "$size",
    "$elemMatch",
    "$type",
    "$mod",
    "$nor",
];

/// Logical operators that take an array of sub-filters.
pub(super) const LOGICAL_OPERATORS: &[&str] = &["$and", "$or", "$nor"];

/// Operators that execute code **on the MongoDB server**.
///
/// `$where` and `$function` run arbitrary JavaScript inside the database
/// process; `$accumulator` and `$eval` are the aggregation-stage equivalents.
/// If an application interpolates user input into a filter, any of these turns
/// a query into remote code execution on the database host.
///
/// `ob:db` protects itself from the equivalent SQL injection with an
/// identifier/operator allowlist (`validate_ident`, `validate_op`); this is the
/// `ob:mongo` counterpart. The operators can be re-enabled explicitly with
/// `mongo.connect(uri, { allow_server_side_js = true })` for applications that
/// genuinely need them.
pub(super) const SERVER_SIDE_JS_OPERATORS: &[&str] =
    &["$where", "$function", "$accumulator", "$eval"];

/// Operators allowed at the top level of a filter document.
///
/// Anything else starting with `$` is rejected: it is either a query operator
/// that has no place in a filter (`$expr`, `$jsonSchema`, …) or one of the
/// server-side JavaScript operators above.
pub(super) const ALLOWED_FILTER_OPERATORS: &[&str] = &["$and", "$or", "$nor", "$text", "$comment"];

/// Update operators accepted at the top level of an update document.
pub(super) const ALLOWED_UPDATE_OPERATORS: &[&str] = &[
    "$set",
    "$unset",
    "$inc",
    "$mul",
    "$min",
    "$max",
    "$rename",
    "$currentDate",
    "$setOnInsert",
    "$push",
    "$pushAll",
    "$pull",
    "$pop",
    "$addToSet",
    "$bit",
];

/// Aggregation stages accepted at the top level of a pipeline.
pub(super) const ALLOWED_PIPELINE_STAGES: &[&str] = &[
    "$match",
    "$project",
    "$addFields",
    "$set",
    "$unset",
    "$group",
    "$sort",
    "$limit",
    "$skip",
    "$unwind",
    "$replaceRoot",
    "$replaceWith",
    "$count",
    "$lookup",
    "$facet",
    "$bucket",
    "$bucketAuto",
    "$sample",
    "$sortByCount",
    "$redact",
    "$out",
    "$merge",
];

/// Rejects server-side JavaScript operators anywhere inside a document.
///
/// The walk is recursive so an operator nested in `$and`, `$expr`, `$lookup`
/// or an aggregation stage is caught too.
fn reject_server_side_js_bson(value: &Bson, allow_server_side_js: bool) -> Result<(), String> {
    match value {
        Bson::Document(inner) => reject_server_side_js(inner, allow_server_side_js),
        Bson::Array(items) => {
            for item in items {
                reject_server_side_js_bson(item, allow_server_side_js)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) fn reject_server_side_js(
    doc: &Document,
    allow_server_side_js: bool,
) -> Result<(), String> {
    if allow_server_side_js {
        return Ok(());
    }
    for (key, value) in doc {
        if SERVER_SIDE_JS_OPERATORS.contains(&key.as_str()) {
            return Err(format!(
                "ob:mongo: operator '{key}' is not allowed — it executes code on the database server. \
                 Use mongo.connect(uri, {{ allow_server_side_js = true }}) if this is intentional."
            ));
        }
        reject_server_side_js_bson(value, allow_server_side_js)?;
    }
    Ok(())
}

/// Validates a filter document: top-level and logical-subfilter (`$and`/`$or`/`$nor`)
/// operators are allowlisted, field predicate operators are allowlisted, and
/// server-side JavaScript is rejected at any depth.
pub(super) fn validate_filter(doc: &Document, allow_server_side_js: bool) -> Result<(), String> {
    fn check_filter_doc(doc: &Document) -> Result<(), String> {
        for (key, val) in doc {
            if key.starts_with('$') {
                if !ALLOWED_FILTER_OPERATORS.contains(&key.as_str()) {
                    return Err(format!(
                        "ob:mongo: operator '{key}' is not allowed in a filter. \
                         Allowed: {}.",
                        ALLOWED_FILTER_OPERATORS.join(", ")
                    ));
                }
                if LOGICAL_OPERATORS.contains(&key.as_str())
                    && let Bson::Array(items) = val
                {
                    for item in items {
                        if let Bson::Document(sub) = item {
                            check_filter_doc(sub)?;
                        }
                    }
                }
            } else if let Bson::Document(pred) = val {
                check_field_pred(pred)?;
            }
        }
        Ok(())
    }
    fn check_field_pred(doc: &Document) -> Result<(), String> {
        for (key, val) in doc {
            if key.starts_with('$')
                && !BSON_OPERATORS.contains(&key.as_str())
                && key != "$options"
            {
                return Err(format!(
                    "ob:mongo: operator '{key}' is not allowed in a field predicate."
                ));
            }
            if key == "$elemMatch"
                && let Bson::Document(sub) = val
            {
                check_filter_doc(sub)?;
            }
        }
        Ok(())
    }
    reject_server_side_js(doc, allow_server_side_js)?;
    check_filter_doc(doc)
}

/// Validates an update document: only known update operators at the top level.
pub(super) fn validate_update(doc: &Document, allow_server_side_js: bool) -> Result<(), String> {
    for key in doc.keys() {
        if !ALLOWED_UPDATE_OPERATORS.contains(&key.as_str()) {
            return Err(format!(
                "ob:mongo: '{key}' is not a valid update operator. \
                 Allowed: {}.",
                ALLOWED_UPDATE_OPERATORS.join(", ")
            ));
        }
    }
    reject_server_side_js(doc, allow_server_side_js)
}

/// Validates an aggregation pipeline: known stages only, no server-side JavaScript.
pub(super) fn validate_pipeline(
    stages: &[Document],
    allow_server_side_js: bool,
) -> Result<(), String> {
    for stage in stages {
        for key in stage.keys() {
            if !ALLOWED_PIPELINE_STAGES.contains(&key.as_str()) {
                return Err(format!(
                    "ob:mongo: '{key}' is not a valid aggregation stage. \
                     Allowed: {}.",
                    ALLOWED_PIPELINE_STAGES.join(", ")
                ));
            }
        }
        reject_server_side_js(stage, allow_server_side_js)?;
    }
    Ok(())
}

/// Validates a field name used in a sort or projection.
pub(super) fn validate_field(name: &str) -> LuaResult<()> {
    if name.is_empty() || name.contains('\0') || name.starts_with('$') {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:mongo invalid field name '{name}'"
        )));
    }
    Ok(())
}

/// Fuzzing entry point: any filter that passes validation must contain no server-side JS
/// operator as an object key at any depth.
#[doc(hidden)]
pub fn fuzz_filter(json: &[u8]) {
    fn has_js_key(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(m) => m
                .iter()
                .any(|(k, v)| SERVER_SIDE_JS_OPERATORS.contains(&k.as_str()) || has_js_key(v)),
            serde_json::Value::Array(a) => a.iter().any(has_js_key),
            _ => false,
        }
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(json) else {
        return;
    };
    let Ok(doc) = mongodb::bson::to_document(&value) else {
        return;
    };
    if validate_filter(&doc, false).is_ok() {
        assert!(
            !has_js_key(&value),
            "a filter containing a server-side JS operator was accepted: {value}"
        );
    }
}
