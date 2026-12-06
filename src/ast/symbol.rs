#[derive(Debug, Clone, Default)]
pub(crate) struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_row: usize,
    pub end_row: usize,
    pub node_start: usize,
    pub node_end: usize,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SymbolKind {
    Function,
    Method,
    Class,
    Impl,
    Const,
    Var,
    Type,
    Enum,
    Module,
    Imports,
    Field,
    Element,
    Test,
    #[default]
    Other,
}

impl SymbolKind {
    pub(crate) fn from_tag(tag: &str) -> Self {
        match tag {
            "fn" | "function" => SymbolKind::Function,
            "method" => SymbolKind::Method,
            "class" | "struct" | "trait" | "interface" => SymbolKind::Class,
            "variant" => SymbolKind::Field,
            "impl" => SymbolKind::Impl,
            "const" => SymbolKind::Const,
            "var" | "let" => SymbolKind::Var,
            "type" => SymbolKind::Type,
            "enum" => SymbolKind::Enum,
            "mod" | "module" | "namespace" => SymbolKind::Module,
            "imports" => SymbolKind::Imports,
            "field" => SymbolKind::Field,
            "element" => SymbolKind::Element,
            "test" => SymbolKind::Test,
            _ => SymbolKind::Other,
        }
    }

    pub(crate) fn tag(self) -> &'static str {
        match self {
            SymbolKind::Function => "fn",
            SymbolKind::Method   => "method",
            SymbolKind::Class    => "class",
            SymbolKind::Impl     => "impl",
            SymbolKind::Const    => "const",
            SymbolKind::Var      => "var",
            SymbolKind::Type     => "type",
            SymbolKind::Enum     => "enum",
            SymbolKind::Module   => "mod",
            SymbolKind::Imports  => "imports",
            SymbolKind::Field    => "field",
            SymbolKind::Element  => "element",
            SymbolKind::Test     => "test",
            SymbolKind::Other    => "?",
        }
    }
}

impl SymbolKind {
    pub(crate) fn is_container(self) -> bool {
        matches!(self, SymbolKind::Class | SymbolKind::Impl | SymbolKind::Enum | SymbolKind::Type)
    }

    pub(crate) fn rank(self) -> u8 {
        match self {
            SymbolKind::Other => 0,
            SymbolKind::Var | SymbolKind::Const => 1,
            _ => 2,
        }
    }

    pub(crate) fn is_definition(self) -> bool {
        matches!(
            self,
            SymbolKind::Function | SymbolKind::Method | SymbolKind::Class | SymbolKind::Impl
                | SymbolKind::Enum | SymbolKind::Module | SymbolKind::Type | SymbolKind::Element | SymbolKind::Test
        )
    }
}
