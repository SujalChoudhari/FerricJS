// Precompiled FerricVM demo: build with `--vm` (no boa_parser shipped in output binary).
const counter = function* (limit) {
    let i = 0;
    while (i < limit) {
        yield i * 10;
        i = i + 1;
    }
};

const g = counter(3);
console.log("yield 1: " + g.next().value);
console.log("yield 2: " + g.next().value);
console.log("yield 3: " + g.next().value);
console.log("done:    " + g.next().done);
