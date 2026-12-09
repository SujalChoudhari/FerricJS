console.log(typeof top);
var top = 1;
if (true) {
    var top = top + 1;
}
console.log(top);

function child(parameter) {
    console.log(typeof outer);
    var parameter;
    console.log(parameter);
    for (var i = 0; i < 2; i++) {
        var outer = i;
    }
    console.log(typeof i);
    return () => outer + i;
}

var outer = 9;
const read = child("preserved");
console.log(read());
console.log(outer);
console.log(typeof read);
console.log(typeof null);
console.log(void console.log("void operand"));
