const parsed = JSON.parse('{"2":0,"1":1,"key":[true,false,null,"\\ud800"],"key2":-0,"__proto__":7,"2":4}');
console.log(Object.keys(parsed).join(","));
console.log(parsed[2]);
console.log(parsed.key[0]);
console.log(parsed.key[1]);
console.log(parsed.key[2]);
console.log(parsed.key[3] === "\ud800");
console.log(1 / parsed.key2);
console.log(parsed.__proto__);
console.log(Object.getPrototypeOf(parsed) === Object.prototype);
console.log(JSON.parse("1e400") === Infinity);
console.log(JSON.parse({toString() {return "2.5e-1";}}));
function invalid(text) {
    try { JSON.parse(text); } catch (error) { console.log(error.name); }
}
invalid("[1,]");
invalid("01");
invalid("1e+");
invalid('{"a":true,}');
invalid('"\\x00"');
invalid("\u00a0null");
const revived = JSON.parse('{"a":0,"a":1.00,"b":2,"c":[3,4]}', function (key, value, context) {
    if (key === "a") {
        console.log(context.source);
        this.b = 8;
        return value + 1;
    }
    if (key === "b") {
        console.log(context.source);
        console.log(value);
        return undefined;
    }
    if (key === "0") {
        console.log(context.source);
        return undefined;
    }
    if (key === "") {
        console.log(Object.keys(context).length);
    }
    return value;
});
console.log(revived.a);
console.log(Object.hasOwn(revived, "b"));
console.log(0 in revived.c);
console.log(revived.c.length);
console.log(JSON.parse("-0", function (key, value, context) { return context.source; }));
const raw = JSON.rawJSON("1.00");
console.log(JSON.isRawJSON(raw));
console.log(JSON.isRawJSON({rawJSON: "1.00"}));
console.log(Object.isFrozen(raw));
console.log(Object.getPrototypeOf(raw) === null);
console.log(raw.rawJSON);
console.log(JSON.stringify({x: raw, y: [JSON.rawJSON("true")]}));
try { JSON.rawJSON(" 1"); } catch (error) { console.log(error.name); }
try { JSON.rawJSON("[1]"); } catch (error) { console.log(error.name); }
console.log(JSON.stringify({x: 1, y: [2, , 3]}, null, 2));
console.log(JSON.stringify({x: 1, y: 2, z: 3}, ["z", new String("x"), "z"], "."));
console.log(JSON.stringify({x: 1, y: 2}, function (key, value) {
    if (key === "x") {
        return this.y + value;
    }
    if (key === "y") {
        return undefined;
    }
    return value;
}));
console.log(JSON.stringify({toJSON() { return 2; }}, function (key, value) {
    return value + 1;
}));
const gap = new String("x");
gap.toString = function () { return "--"; };
const name = new Number(5);
name.toString = function () { return "y"; };
console.log(JSON.stringify({x: 1, y: 2}, [name], gap));
