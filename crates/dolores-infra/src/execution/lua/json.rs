use mlua::{Lua, LuaSerdeExt, Table, Value};
use std::{collections::HashSet, ffi::c_void};

pub(super) fn register(lua: &Lua) -> mlua::Result<()> {
    let json = lua.create_table()?;
    json.set("null", lua.null())?;
    json.set(
        "encode",
        lua.create_function(|lua, value: Value| {
            // Validate before serde: implicit array conversion can discard mixed
            // table fields, and mixed-table detection classifies empty objects
            // as arrays. Keep the normal empty-object rule and reject ambiguity.
            validate(
                &value,
                lua.array_metatable().to_pointer(),
                &mut HashSet::new(),
                0,
            )?;
            let value: serde_json::Value = lua.from_value(value)?;
            serde_json::to_string(&value).map_err(mlua::Error::external)
        })?,
    )?;
    json.set(
        "decode",
        lua.create_function(|lua, source: String| {
            let value: serde_json::Value =
                serde_json::from_str(&source).map_err(mlua::Error::external)?;
            // Default serde options preserve JSON nulls and empty-array identity.
            lua.to_value(&value)
        })?,
    )?;
    json.set(
        "array",
        lua.create_function(|lua, value: Option<Table>| {
            let table = match value {
                Some(table) => table,
                None => lua.create_table()?,
            };
            table.set_metatable(Some(lua.array_metatable()))?;
            Ok(table)
        })?,
    )?;
    lua.register_module("json", json)
}

fn validate(
    value: &Value,
    array_metatable: *const c_void,
    active: &mut HashSet<*const c_void>,
    depth: usize,
) -> mlua::Result<()> {
    if matches!(value, Value::Number(value) if !value.is_finite()) {
        return Err(mlua::Error::runtime(
            "JSON cannot encode a non-finite number",
        ));
    }
    let Value::Table(table) = value else {
        return Ok(());
    };
    if depth >= 128 {
        return Err(mlua::Error::runtime("JSON nesting exceeds 128 levels"));
    }
    let pointer = table.to_pointer();
    if !active.insert(pointer) {
        return Err(mlua::Error::runtime("JSON cannot encode a cyclic table"));
    }
    let mut strings = 0;
    let mut integers = 0;
    let mut maximum = 0;
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        match key {
            Value::String(_) => strings += 1,
            Value::Integer(index) if index > 0 => {
                integers += 1;
                maximum = maximum.max(usize::try_from(index).map_err(mlua::Error::external)?);
            }
            _ => {
                return Err(mlua::Error::runtime(
                    "JSON keys must be strings or consecutive positive integer indices",
                ));
            }
        }
        validate(&value, array_metatable, active, depth + 1)?;
    }
    let is_array = table
        .metatable()
        .is_some_and(|meta| meta.to_pointer() == array_metatable);
    if (strings > 0 && (integers > 0 || is_array)) || maximum != integers {
        return Err(mlua::Error::runtime(
            "JSON cannot encode a mixed or sparse table; use a string-keyed object or a dense array",
        ));
    }
    active.remove(&pointer);
    Ok(())
}
