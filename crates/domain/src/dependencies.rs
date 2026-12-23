use std::fmt;

use serde_json::Value;

#[derive(Debug)]
pub enum TaskDependenciesError {
    NotArray,
    InvalidJson(serde_json::Error),
}

impl fmt::Display for TaskDependenciesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotArray => f.write_str("task dependencies must be a JSON array"),
            Self::InvalidJson(err) => write!(f, "invalid task dependencies JSON: {err}"),
        }
    }
}

impl std::error::Error for TaskDependenciesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotArray => None,
            Self::InvalidJson(err) => Some(err),
        }
    }
}

/// Decode stored dependency IDs, retaining their order and duplicates.
pub fn parse_task_dependencies(raw: Option<&str>) -> Result<Vec<String>, TaskDependenciesError> {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return Ok(Vec::new());
    };
    let parsed = serde_json::from_str(raw).map_err(TaskDependenciesError::InvalidJson)?;
    let Value::Array(values) = parsed else {
        return Err(TaskDependenciesError::NotArray);
    };
    Ok(values
        .into_iter()
        .filter_map(|value| match value {
            Value::String(id) => Some(id),
            _ => None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[test]
    fn absent_or_empty_dependencies_have_no_ids() {
        for raw in [None, Some(""), Some("[]"), Some(" \t\n[]\r\n ")] {
            assert!(parse_task_dependencies(raw).unwrap().is_empty());
        }
    }

    #[test]
    fn keeps_only_strings_in_order_with_duplicates() {
        assert_eq!(
            parse_task_dependencies(Some(r#"["b",5,true,false,"a",null,{},["nested"],"b",""]"#))
                .unwrap(),
            ["b", "a", "b", ""],
        );
    }

    #[test]
    fn ignores_valid_out_of_f64_range_numbers_without_losing_ids() {
        assert_eq!(
            parse_task_dependencies(Some(
                r#"["a",1e400,-1e400,1e-400,999999999999999999999999999999,"b"]"#
            ))
            .unwrap(),
            ["a", "b"],
        );
        assert!(matches!(
            parse_task_dependencies(Some("1e400")),
            Err(TaskDependenciesError::NotArray),
        ));
    }

    #[test]
    fn distinguishes_non_arrays_from_malformed_json() {
        for raw in ["{}", "null", "5", "true", "false", r#""id""#] {
            assert!(matches!(
                parse_task_dependencies(Some(raw)),
                Err(TaskDependenciesError::NotArray),
            ));
        }
        for raw in ["[", " ", "[] trailing", "[1,]", "[1e]", "[01]"] {
            assert!(matches!(
                parse_task_dependencies(Some(raw)),
                Err(TaskDependenciesError::InvalidJson(_)),
            ));
        }
    }

    #[test]
    fn rejects_excessively_nested_json_within_safe_depth_limit() {
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert!(matches!(
            parse_task_dependencies(Some(&deep)),
            Err(TaskDependenciesError::InvalidJson(_)),
        ));
    }

    #[test]
    fn error_implements_display_and_error_source() {
        let not_array = parse_task_dependencies(Some("{}")).unwrap_err();
        assert!(!not_array.to_string().is_empty());
        assert!(not_array.source().is_none());

        let invalid = parse_task_dependencies(Some("[")).unwrap_err();
        assert!(!invalid.to_string().is_empty());
        assert!(invalid.source().is_some());
    }
}
