use std::sync::OnceLock;

use crate::ast::LangSpec;

pub(crate) fn symbol_query(lang: LangSpec) -> &'static str {
    match lang {
        LangSpec::Rust       => RUST_QUERY,
        LangSpec::Python     => PYTHON_QUERY,
        LangSpec::Go         => GO_QUERY,
        LangSpec::JavaScript => JS_QUERY,
        LangSpec::TypeScript => TS_QUERY,
        LangSpec::Tsx        => TS_QUERY,
        LangSpec::Xml        => XML_QUERY,
        LangSpec::Html       => HTML_QUERY,
        LangSpec::C          => C_QUERY,
        LangSpec::Cpp        => CPP_QUERY,
        LangSpec::Java       => JAVA_QUERY,
        LangSpec::Ruby       => RUBY_QUERY,
        LangSpec::Zig        => zig_query(),
        LangSpec::Bash       => BASH_QUERY,
    }
}

const RUST_QUERY: &str = r#"
(function_item
  name: (identifier) @fn.name) @fn.def

(struct_item
  name: (type_identifier) @class.name) @class.def

(field_declaration
  name: (field_identifier) @field.name) @field.def

(enum_item
  name: (type_identifier) @enum.name) @enum.def

(trait_item
  name: (type_identifier) @class.name) @class.def

(impl_item
  type: (type_identifier) @impl.name) @impl.def

(impl_item
  type: (generic_type
    type: (type_identifier) @impl.name)) @impl.def

(impl_item
  type: (scoped_type_identifier
    name: (type_identifier) @impl.name)) @impl.def

(impl_item
  type: (generic_type
    type: (scoped_type_identifier
      name: (type_identifier) @impl.name))) @impl.def

(function_signature_item
  name: (identifier) @fn.name) @fn.def

(enum_variant
  name: (identifier) @variant.name) @variant.def

(type_item
  name: (type_identifier) @type.name) @type.def

(mod_item
  name: (identifier) @mod.name) @mod.def

(const_item
  name: (identifier) @const.name) @const.def

(static_item
  name: (identifier) @const.name) @const.def
"#;

const PYTHON_QUERY: &str = r#"
(function_definition
  name: (identifier) @fn.name) @fn.def

(class_definition
  name: (identifier) @class.name) @class.def
"#;

const GO_QUERY: &str = r#"
(function_declaration
  name: (identifier) @fn.name) @fn.def

(method_declaration
  name: (field_identifier) @method.name) @method.def

(type_spec
  name: (type_identifier) @type.name) @type.def

(type_alias
  name: (type_identifier) @type.name) @type.def

(const_spec
  name: (identifier) @const.name) @const.def

(var_spec
  name: (identifier) @var.name) @var.def

(field_declaration
  name: (field_identifier) @field.name) @field.def
"#;

const JS_QUERY: &str = r#"
(function_declaration
  name: (identifier) @fn.name) @fn.def

(class_declaration
  name: (identifier) @class.name) @class.def

(method_definition
  name: (property_identifier) @method.name) @method.def

(lexical_declaration
  (variable_declarator
    name: (identifier) @const.name) @const.def)

(variable_declaration
  (variable_declarator
    name: (identifier) @var.name) @var.def)

(function_expression
  name: (identifier) @fn.name) @fn.def

(generator_function_declaration
  name: (identifier) @fn.name) @fn.def
"#;

const TS_QUERY: &str = r#"
(function_declaration
  name: (identifier) @fn.name) @fn.def

(class_declaration
  name: (type_identifier) @class.name) @class.def

(abstract_class_declaration
  name: (type_identifier) @class.name) @class.def

(interface_declaration
  name: (type_identifier) @class.name) @class.def

(method_definition
  name: (property_identifier) @method.name) @method.def

(method_signature
  name: (property_identifier) @method.name) @method.def

(type_alias_declaration
  name: (type_identifier) @type.name) @type.def

(enum_declaration
  name: (identifier) @enum.name) @enum.def

(lexical_declaration
  (variable_declarator
    name: (identifier) @const.name) @const.def)

(variable_declaration
  (variable_declarator
    name: (identifier) @var.name) @var.def)

(function_expression
  name: (identifier) @fn.name) @fn.def

(generator_function_declaration
  name: (identifier) @fn.name) @fn.def
"#;

const XML_QUERY: &str = r#"
(element
  (STag
    (Name) @element.name)) @element.def

(element
  (EmptyElemTag
    (Name) @element.name)) @element.def
"#;

const HTML_QUERY: &str = r#"
(element
  (start_tag
    (tag_name) @element.name)) @element.def

(element
  (self_closing_tag
    (tag_name) @element.name)) @element.def

(script_element
  (start_tag
    (tag_name) @element.name)) @element.def

(style_element
  (start_tag
    (tag_name) @element.name)) @element.def
"#;

const C_COMMON: &str = r#"
(function_definition
  declarator: (function_declarator
    declarator: (identifier) @fn.name)) @fn.def

(function_definition
  declarator: (pointer_declarator
    declarator: (function_declarator
      declarator: (identifier) @fn.name))) @fn.def

(function_definition
  declarator: (pointer_declarator
    declarator: (pointer_declarator
      declarator: (function_declarator
        declarator: (identifier) @fn.name)))) @fn.def

(declaration
  declarator: (function_declarator
    declarator: (identifier) @fn.name)) @fn.def

(declaration
  declarator: (pointer_declarator
    declarator: (function_declarator
      declarator: (identifier) @fn.name))) @fn.def

(struct_specifier
  name: (type_identifier) @class.name
  body: (field_declaration_list)) @class.def

(union_specifier
  name: (type_identifier) @class.name
  body: (field_declaration_list)) @class.def

(enum_specifier
  name: (type_identifier) @enum.name
  body: (enumerator_list)) @enum.def

(type_definition
  declarator: (type_identifier) @type.name) @type.def

(field_declaration
  declarator: (field_identifier) @field.name) @field.def

(field_declaration
  declarator: (pointer_declarator
    declarator: (field_identifier) @field.name)) @field.def

(field_declaration
  declarator: (array_declarator
    declarator: (field_identifier) @field.name)) @field.def

(enumerator
  name: (identifier) @variant.name) @variant.def

(translation_unit
  (declaration
    declarator: (init_declarator
      declarator: (identifier) @var.name) @var.def))

(translation_unit
  (declaration
    declarator: (init_declarator
      declarator: (pointer_declarator
        declarator: (identifier) @var.name)) @var.def))

(translation_unit
  (declaration
    declarator: (identifier) @var.name) @var.def)

(preproc_def
  name: (identifier) @const.name) @const.def

(preproc_function_def
  name: (identifier) @fn.name) @fn.def
"#;

const C_QUERY: &str = C_COMMON;

const CPP_QUERY: &str = r#"
(function_definition
  declarator: (pointer_declarator
    declarator: (function_declarator
      declarator: (identifier) @fn.name))) @fn.def

(function_definition
  declarator: (function_declarator
    declarator: (identifier) @fn.name)) @fn.def

(function_definition
  declarator: (reference_declarator
    (function_declarator
      declarator: (identifier) @fn.name))) @fn.def

(function_definition
  declarator: (function_declarator
    declarator: (field_identifier) @method.name)) @method.def

(function_definition
  declarator: (function_declarator
    declarator: (qualified_identifier
      name: (identifier) @method.name))) @method.def

(function_definition
  declarator: (reference_declarator
    (function_declarator
      declarator: (qualified_identifier
        name: (identifier) @method.name)))) @method.def

(function_definition
  declarator: (pointer_declarator
    declarator: (function_declarator
      declarator: (qualified_identifier
        name: (identifier) @method.name)))) @method.def

(field_declaration
  declarator: (function_declarator
    declarator: (field_identifier) @method.name)) @method.def

(declaration
  declarator: (function_declarator
    declarator: (identifier) @fn.name)) @fn.def

(class_specifier
  name: (type_identifier) @class.name
  body: (field_declaration_list)) @class.def

(struct_specifier
  name: (type_identifier) @class.name
  body: (field_declaration_list)) @class.def

(union_specifier
  name: (type_identifier) @class.name
  body: (field_declaration_list)) @class.def

(enum_specifier
  name: (type_identifier) @enum.name
  body: (enumerator_list)) @enum.def

(namespace_definition
  name: (namespace_identifier) @mod.name) @mod.def

(alias_declaration
  name: (type_identifier) @type.name) @type.def

(type_definition
  declarator: (type_identifier) @type.name) @type.def

(concept_definition
  name: (identifier) @type.name) @type.def

(field_declaration
  declarator: (field_identifier) @field.name) @field.def

(field_declaration
  declarator: (pointer_declarator
    declarator: (field_identifier) @field.name)) @field.def

(field_declaration
  declarator: (reference_declarator
    (field_identifier) @field.name)) @field.def

(field_declaration
  declarator: (array_declarator
    declarator: (field_identifier) @field.name)) @field.def

(enumerator
  name: (identifier) @variant.name) @variant.def

(translation_unit
  (declaration
    declarator: (init_declarator
      declarator: (identifier) @var.name) @var.def))

(declaration_list
  (declaration
    declarator: (init_declarator
      declarator: (identifier) @var.name) @var.def))

(preproc_def
  name: (identifier) @const.name) @const.def

(preproc_function_def
  name: (identifier) @fn.name) @fn.def
"#;

const JAVA_QUERY: &str = r#"
(class_declaration
  name: (identifier) @class.name) @class.def

(interface_declaration
  name: (identifier) @interface.name) @interface.def

(enum_declaration
  name: (identifier) @enum.name) @enum.def

(record_declaration
  name: (identifier) @class.name) @class.def

(annotation_type_declaration
  name: (identifier) @interface.name) @interface.def

(method_declaration
  name: (identifier) @method.name) @method.def

(constructor_declaration
  name: (identifier) @method.name) @method.def

(compact_constructor_declaration
  name: (identifier) @method.name) @method.def

(annotation_type_element_declaration
  name: (identifier) @method.name) @method.def

(field_declaration
  declarator: (variable_declarator
    name: (identifier) @field.name) @field.def)

(constant_declaration
  declarator: (variable_declarator
    name: (identifier) @const.name) @const.def)

(enum_constant
  name: (identifier) @variant.name) @variant.def
"#;

const RUBY_QUERY: &str = r#"
(class
  name: (constant) @class.name) @class.def

(class
  name: (scope_resolution
    name: (constant) @class.name)) @class.def

(module
  name: (constant) @mod.name) @mod.def

(module
  name: (scope_resolution
    name: (constant) @mod.name)) @mod.def

(method
  name: (_) @method.name) @method.def

(singleton_method
  name: (_) @method.name) @method.def

(assignment
  left: (constant) @const.name) @const.def
"#;

const BASH_QUERY: &str = r#"
(function_definition
  name: (word) @fn.name) @fn.def

(program
  (variable_assignment
    name: (variable_name) @var.name) @var.def)

(program
  (declaration_command
    (variable_assignment
      name: (variable_name) @var.name)) @var.def)
"#;

fn zig_query() -> &'static str {
    static QUERY: OnceLock<String> = OnceLock::new();
    QUERY.get_or_init(|| {
        let parents = ["source_file", "struct_declaration", "union_declaration", "enum_declaration", "opaque_declaration"];
        let kinds = [
            ("struct_declaration", "class"),
            ("union_declaration", "class"),
            ("opaque_declaration", "class"),
            ("enum_declaration", "enum"),
            ("error_set_declaration", "enum"),
        ];
        let mut q = String::new();
        for parent in parents {
            for (value, tag) in kinds {
                q.push_str(&format!(
                    "({parent} (variable_declaration (identifier) @{tag}.name ({value})) @{tag}.def)\n"
                ));
            }
            q.push_str(&format!("({parent} (variable_declaration (identifier) @const.name) @const.def)\n"));
        }
        q.push_str(r#"
(function_declaration
  name: (identifier) @fn.name) @fn.def

(container_field
  name: (identifier) @field.name) @field.def

(test_declaration
  (string
    (string_content) @test.name)) @test.def

(test_declaration
  (identifier) @test.name) @test.def
"#);
        q
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Query;

    #[test]
    fn every_symbol_query_compiles() {
        for &lang in LangSpec::all() {
            if let Err(e) = Query::new(&lang.tree_sitter_language(), symbol_query(lang)) {
                panic!("{} symbol query: {e}", lang.name());
            }
        }
    }
}
