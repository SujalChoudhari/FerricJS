// Hybrid AOT + FerricVM demo: static AOT compute + eval + Function + Async/GeneratorFunction.
function staticCompute(n) {
    let total = 0;
    for (let i = 1; i <= n; i++) {
        total = (total + i * i) % 1000000007;
    }
    return total;
}

const x = 10;
console.log("direct eval('x * 3 + 7'):        " + eval("x * 3 + 7"));
console.log("indirect (0, eval)('20 + 22'):   " + (0, eval)("20 + 22"));

const rule = new Function("a", "b", "return (a * 3 + b) % 1000000007;");
console.log("new Function(10, 5):             " + rule(10, 5));
console.log("rule.toString():                 " + rule.toString().replaceAll("\n", " "));

const gen = new GeneratorFunction("start", "yield start + 1; yield start + 2;");
const g = gen(100);
console.log("GeneratorFunction next #1:       " + g.next().value);
console.log("GeneratorFunction next #2:       " + g.next().value);

console.log("staticCompute(100000) in AOT:    " + staticCompute(100000));
