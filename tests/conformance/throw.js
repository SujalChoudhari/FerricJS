function fail() {
    console.log("before exception");
    throw "sentinel exception";
}
fail();
console.log("after exception");
