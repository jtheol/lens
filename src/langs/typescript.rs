use anyhow::{Result, anyhow};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, Tree};

use crate::engine::{
    ANNOTATION_PREFIX, Changes, Dedent, Edit, back_over_spaces, expand_to_full_line, skip_line_end,
};
use crate::langs::LensOptions;

const NOISE_NAMES: &[&str] = &["console", "logger", "log", "metrics", "debug"];

const FUNCTION_KINDS: &[&str] = &[
    "function_declaration",
    "function_expression",
    "arrow_function",
    "method_definition",
    "generator_function_declaration",
    "class_declaration",
];

pub fn collect_changes(source: &str, is_tsx: bool, opts: &LensOptions) -> Result<Changes> {
    let language: Language = if is_tsx {
        tree_sitter_typescript::LANGUAGE_TSX.into()
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    };

    let mut parser = Parser::new();
    parser.set_language(&language)?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| anyhow!("Failed to parse TypeScript source"))?;

    let mut changes = Changes::default();

    if opts.strip_noise {
        for stmt in find_nodes(&language, &tree, source, "(expression_statement) @node")? {
            if is_noise_statement(stmt, source) {
                let (start, end) = expand_to_full_line(source, stmt.start_byte(), stmt.end_byte());
                changes.edits.push(Edit {
                    start_byte: start,
                    end_byte: end,
                    replacement: String::new(),
                });
            }
        }
    }

    if opts.unwrap_try {
        for stmt in find_nodes(&language, &tree, source, "(try_statement) @node")? {
            unwrap_try(source, stmt, opts.annotate, &mut changes);
        }
    }

    if opts.fold_imports {
        collect_import_edits(&tree, source, opts.annotate, &mut changes.edits);
    }

    Ok(changes)
}

fn find_nodes<'t>(
    language: &Language,
    tree: &'t Tree,
    source: &str,
    pattern: &str,
) -> Result<Vec<Node<'t>>> {
    let query = Query::new(language, pattern)?;
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());

    let mut nodes = Vec::new();
    while let Some(m) = matches.next() {
        nodes.extend(m.captures().iter().map(|cap| cap.node));
    }
    Ok(nodes)
}

fn is_noise_statement(stmt: Node, source: &str) -> bool {
    let Some(mut expr) = stmt.named_child(0) else {
        return false;
    };
    if expr.kind() == "await_expression" {
        let Some(inner) = expr.named_child(0) else {
            return false;
        };
        expr = inner;
    }
    expr.kind() == "call_expression"
        && call_root_name(expr, source).is_some_and(|name| NOISE_NAMES.contains(&name))
}

fn call_root_name<'s>(mut node: Node, source: &'s str) -> Option<&'s str> {
    loop {
        match node.kind() {
            "call_expression" => node = node.child_by_field_name("function")?,
            "member_expression" => {
                let object = node.child_by_field_name("object")?;
                if object.kind() == "this" {
                    let property = node.child_by_field_name("property")?;
                    return property.utf8_text(source.as_bytes()).ok();
                }
                node = object;
            }
            "identifier" => return node.utf8_text(source.as_bytes()).ok(),
            _ => return None,
        }
    }
}

fn unwrap_try(source: &str, stmt: Node, annotate: bool, changes: &mut Changes) {
    let Some(body) = stmt.child_by_field_name("body") else {
        return;
    };
    let catch_body = stmt
        .child_by_field_name("handler")
        .and_then(|h| h.child_by_field_name("body"));
    let finally_body = stmt
        .child_by_field_name("finalizer")
        .and_then(|f| f.child_by_field_name("body"));

    let bytes = source.as_bytes();
    let indent = line_indent(source, stmt.start_byte());
    let label = |text: String| annotate.then_some(text);

    let try_label = match catch_body {
        Some(c) => format!(
            "{ANNOTATION_PREFIX} try/catch ({})",
            summarize_catch(c, source)
        ),
        None => format!("{ANNOTATION_PREFIX} try/finally"),
    };

    let (lead_start, lead_at_line) = back_over_spaces(bytes, stmt.start_byte());
    let (body_start, body_at_line) = skip_line_end(bytes, body.start_byte() + 1);
    let (body_end, body_end_at_line) = block_inner_end(bytes, body, body_start);
    changes.edits.push(Edit {
        start_byte: lead_start,
        end_byte: body_start,
        replacement: bridge(
            indent,
            label(try_label).as_deref(),
            lead_at_line,
            body_at_line,
        ),
    });
    changes
        .dedents
        .extend(block_dedent(source, body_start, body_end, indent.len()));

    let (last_end, last_end_at_line) = match finally_body {
        Some(fin) => {
            let (fin_start, fin_at_line) = skip_line_end(bytes, fin.start_byte() + 1);
            let (fin_end, fin_end_at_line) = block_inner_end(bytes, fin, fin_start);
            let note = label(format!("{ANNOTATION_PREFIX} finally"));
            changes.edits.push(Edit {
                start_byte: body_end,
                end_byte: fin_start,
                replacement: bridge(indent, note.as_deref(), body_end_at_line, fin_at_line),
            });
            changes
                .dedents
                .extend(block_dedent(source, fin_start, fin_end, indent.len()));
            (fin_end, fin_end_at_line)
        }
        None => (body_end, body_end_at_line),
    };

    let (tail_end, tail_at_line) = skip_line_end(bytes, stmt.end_byte());
    changes.edits.push(Edit {
        start_byte: last_end,
        end_byte: tail_end,
        replacement: bridge(indent, None, last_end_at_line, tail_at_line),
    });
}

fn bridge(indent: &str, note: Option<&str>, starts_line: bool, ends_line: bool) -> String {
    let mut text = String::new();
    if !starts_line {
        text.push('\n');
    }
    if let Some(note) = note {
        text.push_str(indent);
        text.push_str(note);
        text.push('\n');
    }
    if !ends_line {
        text.push_str(indent);
    }
    text
}

fn block_inner_end(bytes: &[u8], block: Node, inner_start: usize) -> (usize, bool) {
    let (end, at_line) = back_over_spaces(bytes, block.end_byte() - 1);
    if end < inner_start {
        (inner_start, true)
    } else {
        (end, at_line)
    }
}

fn line_indent(source: &str, pos: usize) -> &str {
    let line_start = source[..pos].rfind('\n').map_or(0, |i| i + 1);
    let line = &source[line_start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn block_dedent(source: &str, start: usize, end: usize, indent: usize) -> Option<Dedent> {
    let bytes = source.as_bytes();
    let min_indent = (start..end)
        .filter(|&p| p == 0 || bytes[p - 1] == b'\n')
        .filter_map(|p| {
            let line = source[p..].lines().next().unwrap_or("");
            let rest = line.trim_start_matches([' ', '\t']);
            (!rest.trim().is_empty()).then_some(line.len() - rest.len())
        })
        .min()?;

    let amount = min_indent.checked_sub(indent).filter(|&a| a > 0)?;
    Some(Dedent {
        start_byte: start,
        end_byte: end,
        amount,
    })
}

fn summarize_catch(body: Node, source: &str) -> String {
    let mut throws = false;
    let mut returns = false;
    let mut logs = false;
    let mut first_call = None;

    let mut stack = vec![body];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "throw_statement" => throws = true,
            "return_statement" => returns = true,
            "expression_statement" if is_noise_statement(node, source) => {
                logs = true;
                continue;
            }
            "call_expression" if first_call.is_none() => {
                first_call = node
                    .child_by_field_name("function")
                    .and_then(|f| f.utf8_text(source.as_bytes()).ok());
            }
            kind if FUNCTION_KINDS.contains(&kind) => continue,
            _ => {}
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }

    let mut parts = Vec::new();
    if let Some(call) = first_call {
        parts.push(format!("calls {}", shorten(call, 30)));
    } else if logs {
        parts.push("logs error".to_string());
    }
    parts.push(
        if throws {
            "rethrows error"
        } else if returns {
            "returns fallback"
        } else {
            "swallows error"
        }
        .to_string(),
    );
    parts.join(", ")
}

fn shorten(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        text
    } else {
        text.chars().take(max - 1).chain(['…']).collect()
    }
}

fn collect_import_edits(tree: &Tree, source: &str, annotate: bool, edits: &mut Vec<Edit>) {
    let root = tree.root_node();
    let mut cursor = root.walk();
    let ranges: Vec<(usize, usize)> = root
        .named_children(&mut cursor)
        .filter(|node| is_import_like(*node, source))
        .map(|node| (node.start_byte(), node.end_byte()))
        .collect();

    if ranges.is_empty() {
        return;
    }

    let mut group_start = ranges[0].0;
    let mut group_end = ranges[0].1;
    let mut count = 1usize;

    for &(start, end) in &ranges[1..] {
        if source[group_end..start].trim().is_empty() {
            group_end = end;
            count += 1;
        } else {
            push_import_edit(source, group_start, group_end, count, annotate, edits);
            group_start = start;
            group_end = end;
            count = 1;
        }
    }

    push_import_edit(source, group_start, group_end, count, annotate, edits);
}

fn is_import_like(node: Node, source: &str) -> bool {
    match node.kind() {
        "import_statement" => true,
        "export_statement" => node.child_by_field_name("source").is_some(),
        "lexical_declaration" | "variable_declaration" => {
            let mut cursor = node.walk();
            let declarators: Vec<Node> = node
                .named_children(&mut cursor)
                .filter(|c| c.kind() == "variable_declarator")
                .collect();
            !declarators.is_empty()
                && declarators.iter().all(|d| {
                    d.child_by_field_name("value")
                        .is_some_and(|value| is_require_call(value, source))
                })
        }
        _ => false,
    }
}

fn is_require_call(mut node: Node, source: &str) -> bool {
    while node.kind() == "member_expression" {
        let Some(object) = node.child_by_field_name("object") else {
            return false;
        };
        node = object;
    }
    node.kind() == "call_expression"
        && node.child_by_field_name("function").is_some_and(|f| {
            f.kind() == "identifier" && f.utf8_text(source.as_bytes()) == Ok("require")
        })
}

fn push_import_edit(
    source: &str,
    start: usize,
    end: usize,
    count: usize,
    annotate: bool,
    edits: &mut Vec<Edit>,
) {
    if annotate {
        let label = if count == 1 { "import" } else { "imports" };
        edits.push(Edit {
            start_byte: start,
            end_byte: end,
            replacement: format!("{ANNOTATION_PREFIX} {count} {label} collapsed"),
        })
    } else {
        let (line_start, line_end) = expand_to_full_line(source, start, end);
        edits.push(Edit {
            start_byte: line_start,
            end_byte: line_end,
            replacement: String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Line, apply, to_text};

    const ALL: LensOptions = LensOptions {
        unwrap_try: true,
        strip_noise: true,
        fold_imports: true,
        annotate: true,
    };

    fn run(source: &str, opts: &LensOptions) -> Vec<Line> {
        apply(source, collect_changes(source, false, opts).unwrap())
    }

    fn lens(source: &str) -> String {
        to_text(&run(source, &ALL))
    }

    #[test]
    fn unwraps_sample() {
        let source = include_str!("../../samples/sample.ts");
        assert_eq!(
            lens(source),
            "// ↳ 2 imports collapsed\n\
             \n\
             async function loadUser(id: string) {\n  \
               // ↳ try/catch (logs error, rethrows error)\n  \
               const res = await fetch(`/api/users/${id}`);\n  \
               return await res.json();\n\
             }\n"
        );
    }

    #[test]
    fn keeps_line_numbers_of_kept_lines() {
        let source = include_str!("../../samples/sample.ts");
        let origins: Vec<_> = run(source, &ALL).iter().map(|l| l.origin).collect();
        assert_eq!(
            origins,
            [None, Some(3), Some(4), None, Some(7), Some(9), Some(14)]
        );
    }

    #[test]
    fn strips_noise_outside_try() {
        assert_eq!(lens("logger.debug(\"x\");\nwork();\n"), "work();\n");
    }

    #[test]
    fn strips_other_noise_forms() {
        let out = lens(
            "class A {\n  run() {\n    this.logger.info(\"a\");\n    await logger.info(\"b\");\n    \
             debug(\"c\");\n    console.log(\"d\").then();\n    keep();\n  }\n}\n",
        );
        assert_eq!(out, "class A {\n  run() {\n    keep();\n  }\n}\n");
    }

    #[test]
    fn keeps_noise_that_shares_a_line() {
        assert_eq!(lens("a(); console.log(1);\nb();\n"), "a(); \nb();\n");
    }

    #[test]
    fn keeps_finally_body() {
        let out = lens(
            "function f() {\n  try {\n    work();\n  } catch (e) {\n    throw e;\n  } finally {\n    \
             conn.close();\n  }\n}\n",
        );
        assert_eq!(
            out,
            "function f() {\n  // ↳ try/catch (rethrows error)\n  work();\n  // ↳ finally\n  \
             conn.close();\n}\n"
        );
    }

    #[test]
    fn unwraps_try_finally_without_catch() {
        let out = lens("try {\n  work();\n} finally {\n  done();\n}\n");
        assert_eq!(out, "// ↳ try/finally\nwork();\n// ↳ finally\ndone();\n");
    }

    #[test]
    fn unwraps_nested_tries() {
        let out = lens(
            "function f() {\n  try {\n    try {\n      inner();\n    } catch (e) {\n      return null;\n    \
             }\n    outer();\n  } catch (e) {\n    throw e;\n  }\n}\n",
        );
        assert_eq!(
            out,
            "function f() {\n  // ↳ try/catch (rethrows error)\n  // ↳ try/catch (returns fallback)\n  \
             inner();\n  outer();\n}\n"
        );
    }

    #[test]
    fn unwraps_one_line_try() {
        assert_eq!(
            lens("try { work(); } catch (e) { report(e); }\n"),
            "// ↳ try/catch (calls report, swallows error)\nwork();\n"
        );
    }

    #[test]
    fn unwraps_without_notes() {
        let opts = LensOptions {
            annotate: false,
            ..ALL
        };
        let out = to_text(&run(
            "if (x) {\n  try {\n    work();\n  } catch (e) {}\n}\n",
            &opts,
        ));
        assert_eq!(out, "if (x) {\n  work();\n}\n");
    }

    #[test]
    fn summarizes_catch_from_the_tree() {
        let out = lens("try {\n  a();\n} catch (e) {\n  const msg = \"return later\";\n}\n");
        assert!(out.contains("(swallows error)"), "{out}");
    }

    #[test]
    fn ignores_throws_in_nested_functions() {
        let out = lens("try {\n  a();\n} catch (e) {\n  later(() => { throw e; });\n}\n");
        assert!(out.contains("(calls later, swallows error)"), "{out}");
    }

    #[test]
    fn folds_other_import_forms() {
        let out = lens(
            "export { a } from \"./a\";\nimport type { B } from \"./b\";\nconst fs = require(\"fs\");\n\
             const x = require(\"x\").default;\n\nexport const y = 1;\n",
        );
        assert_eq!(out, "// ↳ 4 imports collapsed\n\nexport const y = 1;\n");
    }
}
