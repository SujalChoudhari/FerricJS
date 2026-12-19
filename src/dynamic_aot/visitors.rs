use super::*;

pub(super) struct SharedScopeFinder;

impl Visitor<'_> for SharedScopeFinder {
    type BreakTy = ();

    fn visit_try(&mut self, _: &Try) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_with(&mut self, _: &boa_ast::statement::With) -> ControlFlow<()> {
        ControlFlow::Break(())
    }
}

pub(super) struct ClosureFinder;

impl Visitor<'_> for ClosureFinder {
    type BreakTy = ();

    fn visit_arrow_function(&mut self, _: &ArrowFunction) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_function_expression(&mut self, _: &FunctionExpression) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_async_arrow_function(&mut self, _: &AsyncArrowFunction) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_async_function_expression(&mut self, _: &AsyncFunctionExpression) -> ControlFlow<()> {
        ControlFlow::Break(())
    }

    fn visit_async_function_declaration(&mut self, _: &AsyncFunctionDeclaration) -> ControlFlow<()> {
        ControlFlow::Break(())
    }
}

#[derive(Default)]
pub(super) struct ReferencedNames {
    pub(super) bindings: BTreeSet<Sym>,
    pub(super) receiver: bool,
    pub(super) new_target: bool,
}

impl Visitor<'_> for ReferencedNames {
    type BreakTy = std::convert::Infallible;

    fn visit_this(&mut self, _: &This) -> ControlFlow<Self::BreakTy> {
        self.receiver = true;
        ControlFlow::Continue(())
    }

    fn visit_new_target(&mut self, _: &NewTarget) -> ControlFlow<Self::BreakTy> {
        self.new_target = true;
        ControlFlow::Continue(())
    }

    fn visit_identifier(&mut self, name: &Identifier) -> ControlFlow<Self::BreakTy> {
        self.bindings.insert(name.sym());
        ControlFlow::Continue(())
    }

    fn visit_super_property_access(
        &mut self,
        node: &boa_ast::expression::access::SuperPropertyAccess,
    ) -> ControlFlow<Self::BreakTy> {
        self.receiver = true;
        node.visit_with(self)
    }

    fn visit_super_call(
        &mut self,
        node: &boa_ast::expression::SuperCall,
    ) -> ControlFlow<Self::BreakTy> {
        self.receiver = true;
        self.new_target = true;
        node.visit_with(self)
    }
}


pub(super) struct EvalOrDynamicFinder {
    pub(super) eval: Option<Sym>,
}

impl Visitor<'_> for EvalOrDynamicFinder {
    type BreakTy = ();

    fn visit_identifier(&mut self, name: &Identifier) -> ControlFlow<()> {
        if Some(name.sym()) == self.eval {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}
