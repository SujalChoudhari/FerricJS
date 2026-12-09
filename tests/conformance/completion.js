function raise(value) {
    throw value;
}

const marker = {code: 42};
let trace = "";
try {
    raise(marker);
} catch (error) {
    console.log(error === marker);
    trace = trace + error.code;
} finally {
    trace = trace + ":cleanup";
}
console.log(trace);

function returns(override) {
    try {
        try {
            return 7;
        } finally {
            console.log("inner");
        }
    } finally {
        if (override) return 8;
    }
}
console.log(returns(false));
console.log(returns(true));

let i = 0;
while (i < 5) {
    i = i + 1;
    try {
        if (i === 1) continue;
        if (i === 3) break;
        console.log(i);
    } finally {
        console.log("loop:" + i);
    }
}

try {
    try {
        throw "old";
    } finally {
        throw "new";
    }
} catch (error) {
    console.log(error);
}
try {
    throw undefined;
} catch {
    console.log("optional catch binding");
}

try {
    console.log(uninitialized);
    const uninitialized = 1;
} catch (error) {
    console.log(error.name);
}
try {
    const empty = null;
    console.log(empty.property);
} catch (error) {
    console.log(error.name);
}
