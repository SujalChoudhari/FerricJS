use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FunctionKind {
    Ordinary,
    Arrow,
    Method,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BindMode {
    Initialize,
    AssignVar,
    AssignExpr,
}

pub(super) struct Compiler<'a> {
    pub(super) interner: &'a Interner,
    pub(super) functions: HashMap<Sym, usize>,
    pub(super) facts: Facts,
    pub(super) intrinsics: Intrinsics,
    pub(super) specialize: bool,
    pub(super) signatures: Signatures,
    pub(super) borrowed_arrays: std::collections::HashSet<Sym>,
    pub(super) unboxed_vec_params: HashMap<Sym, VecMode>,
    pub(super) int_overrides: std::collections::HashSet<Sym>,
    pub(super) returns_int: bool,
    pub(super) returns_number: bool,
    pub(super) returns_number_opt: bool,
    pub(super) returns_boolean: bool,
    pub(super) control_targets: Vec<ControlTarget>,
    pub(super) completion_boundary: Option<usize>,
    pub(super) shared_bindings: bool,
    pub(super) with_scopes: Vec<String>,
    pub(super) with_binding_depths: HashMap<Sym, usize>,
    pub(super) asynchronous: bool,
    pub(super) in_async_generator: bool,
    pub(super) strict: bool,
    pub(super) receiver: &'static str,
    pub(super) new_target: &'static str,
    pub(super) home_object: Option<&'static str>,
    pub(super) super_ctor: Option<&'static str>,
    pub(super) pending_label: Option<Sym>,
    pub(super) private_ids: HashMap<Sym, u64>,
    pub(super) next_private_id: std::rc::Rc<std::cell::Cell<u64>>,
    pub(super) test_host: bool,
    pub(super) module_referrer: Option<usize>,
    pub(super) allow_ferric_vm: bool,
    pub(super) force_ferric_vm: bool,
    pub(super) uses_ferric_vm: std::cell::Cell<bool>,
    pub(super) vm_needs_parser: std::cell::Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ControlTarget {
    Loop(Option<Sym>),
    Switch,
    Label(Sym),
}

#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Break,
    Continue,
}

impl<'a> Compiler<'a> {
    pub(super) fn new(interner: &'a Interner, specialize: bool, shared_bindings: bool) -> Self {
        let intrinsics = Intrinsics {
            length: interner.get("length"),
            number: interner.get("Number"),
            infinity: interner.get("Infinity"),
            nan: interner.get("NaN"),
            undefined: interner.get("undefined"),
            array: interner.get("Array"),
            fill: interner.get("fill"),
            slice: interner.get("slice"),
            split: interner.get("split"),
            push: interner.get("push"),
            pop: interner.get("pop"),
            parse_int: interner.get("parseInt"),
            math: interner.get("Math"),
            object: interner.get("Object"),
            keys: interner.get("keys"),
            char_code_at: interner.get("charCodeAt"),
            trim: interner.get("trim"),
            char_at: interner.get("charAt"),
            index_of: interner.get("indexOf"),
            last_index_of: interner.get("lastIndexOf"),
            substring: interner.get("substring"),
            string: interner.get("String"),
        };
        Self {
            intrinsics,
            interner,
            functions: HashMap::new(),
            facts: Facts::default(),
            signatures: Signatures::default(),
            borrowed_arrays: std::collections::HashSet::new(),
            unboxed_vec_params: HashMap::new(),
            int_overrides: std::collections::HashSet::new(),
            returns_int: false,
            returns_number: false,
            returns_number_opt: false,
            returns_boolean: false,
            control_targets: Vec::new(),
            completion_boundary: None,
            shared_bindings,
            with_scopes: Vec::new(),
            with_binding_depths: HashMap::new(),
            asynchronous: false,
            in_async_generator: false,
            strict: false,
            receiver: "runtime::global_this()",
            new_target: "Value::Undefined",
            home_object: None,
            super_ctor: None,
            pending_label: None,
            private_ids: HashMap::new(),
            next_private_id: std::rc::Rc::new(std::cell::Cell::new(1)),
            test_host: false,
            module_referrer: None,
            specialize,
            allow_ferric_vm: false,
            force_ferric_vm: false,
            uses_ferric_vm: std::cell::Cell::new(false),
            vm_needs_parser: std::cell::Cell::new(false),
        }
    }

    pub(super) fn name(&self, symbol: Sym) -> Option<&str> {
        self.interner.resolve_expect(symbol).utf8()
    }

    pub(super) fn error_name(&self, symbol: Sym) -> Option<&str> {
        self.name(symbol).filter(|name| matches!(*name,
            "Error" | "EvalError" | "RangeError" | "ReferenceError" | "SyntaxError" | "TypeError" | "URIError"
        ))
    }

    pub(super) fn reserved(&self, symbol: Sym) -> bool {
        matches!(
            self.name(symbol),
            Some(
                "console"
                    | "Number"
                    | "String"
                    | "Array"
                    | "Object"
                    | "Math"
                    | "parseInt"
                    | "readText"
                    | "undefined"
                    | "Infinity"
                    | "NaN"
                    | "Error"
                    | "performance"
                    | "Promise"
                    | "JSON"
            )
        )
    }

    pub(super) fn can_resolve_global_property(&self, symbol: Sym) -> bool {
        // Keep unavailable standard and harness bindings visible as lowering
        // gaps. Treating them as absent would give misleading negative passes.
        self.shared_bindings && !self.reserved(symbol) && self.error_name(symbol).is_none()
            && !matches!(self.name(symbol), Some(
                "Intl" | "eval" | "globalThis" |
                "escape" | "unescape" | "$262" | "$DONE" | "print"
            ))
    }

    pub(super) fn binding(&self, locals: &mut Locals, name: Sym, mutable: bool) -> Result<()> {
        if !self.shared_bindings
            && (self.reserved(name) || self.functions.contains_key(&name) || locals.contains_key(&name))
        {
            return Err("shadowed or reserved binding is outside the native subset".into());
        }
        locals.insert(name, mutable);
        Ok(())
    }

}

impl<'a> Compiler<'a> {
    pub(super) fn text(&self, symbol: Sym) -> String {
        format!(
            "Value::static_text(&{:?})",
            self.interner.resolve_expect(symbol).utf16()
        )
    }

    pub(super) fn private_method_name(&self, symbol: Sym, kind: MethodDefinitionKind) -> String {
        let prefix = match kind {
            MethodDefinitionKind::Get => "get #",
            MethodDefinitionKind::Set => "set #",
            _ => "#",
        };
        let units = prefix.encode_utf16()
            .chain(self.interner.resolve_expect(symbol).utf16().iter().copied())
            .collect::<Vec<_>>();
        format!("Value::static_text(&{units:?})")
    }

    pub(super) fn record_with_bindings(&mut self, names: impl IntoIterator<Item = Sym>) {
        if !self.with_scopes.is_empty() {
            let depth = self.with_scopes.len();
            self.with_binding_depths.extend(names.into_iter().map(|name| (name, depth)));
        }
    }

    pub(super) fn with_objects(&self, sym: Sym) -> &[String] {
        &self.with_scopes[self.with_binding_depths.get(&sym).copied().unwrap_or(0)..]
    }

    pub(super) fn with_lookup(&self, sym: Sym) -> Option<String> {
        let objects = self.with_objects(sym);
        if objects.is_empty() {
            return None;
        }
        let objects = objects.iter().rev().map(|name| format!("&{name}")).collect::<Vec<_>>();
        Some(format!(
            "let __key = {}; let __object = runtime::resolve_with(&__key, &[{}])?;",
            self.text(sym), objects.join(", ")
        ))
    }

    pub(super) fn with_read(&self, name: Identifier, locals: &Locals) -> String {
        self.expression_inner(&Expression::Identifier(name), locals)
            .unwrap_or_else(|_| format!("runtime::read_global({}, false)?", self.text(name.sym())))
    }

    pub(super) fn with_write(&self, sym: Sym, locals: &Locals, value: &str) -> String {
        let fallback = match locals.get(&sym) {
            Some(mutable) => format!("v{}.set(__value, {mutable})?", sym.get()),
            None => format!("runtime::write_global(__key.clone(), __value, {})?", self.strict),
        };
        format!(
            "{{ let __value = {value}; if let Some(__target) = __object {{
                runtime::write_with_binding(__target, &__key, __value, {})?
            }} else {{ {fallback} }} }}", self.strict
        )
    }

    pub(super) fn can_assign_binding(&self, locals: &Locals, symbol: Sym) -> bool {
        locals.get(&symbol).is_some_and(|mutable| *mutable || self.shared_bindings)
    }

    pub(super) fn merge_vm_usage(&self, body: &Self) {
        self.uses_ferric_vm.set(self.uses_ferric_vm.get() || body.uses_ferric_vm.get());
        self.vm_needs_parser.set(self.vm_needs_parser.get() || body.vm_needs_parser.get());
    }

    pub(super) fn clone_for_body(&self, receiver: &'static str, home_object: Option<&'static str>, super_ctor: Option<&'static str>) -> Self {
        Self {
            interner: self.interner,
            intrinsics: self.intrinsics,
            functions: self.functions.clone(),
            facts: Facts::default(),
            signatures: Signatures::default(),
            borrowed_arrays: Default::default(),
            unboxed_vec_params: Default::default(),
            int_overrides: Default::default(),
            returns_int: false,
            returns_number: false,
            returns_number_opt: false,
            returns_boolean: false,
            control_targets: Vec::new(),
            completion_boundary: None,
            specialize: false,
            shared_bindings: true,
            with_scopes: self.with_scopes.clone(),
            with_binding_depths: self.with_binding_depths.clone(),
            asynchronous: false,
            in_async_generator: false,
            strict: true,
            receiver,
            new_target: self.new_target,
            home_object,
            super_ctor,
            pending_label: None,
            private_ids: self.private_ids.clone(),
            next_private_id: self.next_private_id.clone(),
            test_host: self.test_host,
            module_referrer: self.module_referrer,
            allow_ferric_vm: self.allow_ferric_vm,
            force_ferric_vm: self.force_ferric_vm,
            uses_ferric_vm: std::cell::Cell::new(false),
            vm_needs_parser: std::cell::Cell::new(false),
        }
    }

}
