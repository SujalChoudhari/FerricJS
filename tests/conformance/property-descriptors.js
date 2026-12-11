function show(descriptor) {
    console.log(descriptor.value);
    console.log(descriptor.writable);
    console.log(descriptor.enumerable);
    console.log(descriptor.configurable);
}
const item = {field: undefined};
show(Object.getOwnPropertyDescriptor(item, "field"));
console.log(item.propertyIsEnumerable("field"));
console.log(Object.getOwnPropertyDescriptor(item, "toString"));
const array = [4, , 9];
array.tag = "named";
show(Object.getOwnPropertyDescriptor(array, "length"));
show(Object.getOwnPropertyDescriptor(array, 0));
show(Object.getOwnPropertyDescriptor(array, "tag"));
console.log(Object.getOwnPropertyDescriptor(array, 1));
console.log(array.propertyIsEnumerable(0));
console.log(array.propertyIsEnumerable("length"));
show(Object.getOwnPropertyDescriptor("abc", 1));
show(Object.getOwnPropertyDescriptor("abc", "length"));
show(Object.getOwnPropertyDescriptor(Number, "POSITIVE_INFINITY"));
show(Object.getOwnPropertyDescriptor(Number.isFinite, "length"));
show(Object.getOwnPropertyDescriptor(Number.isFinite, "name"));
Number.isFinite.name = "ignored";
console.log(Number.isFinite.name);
console.log(delete Number.isFinite.name);
Number.isFinite.name = "renamed";
console.log(Object.getOwnPropertyDescriptor(Number.isFinite, "name"));
Number.isFinite.extra = "ordinary";
show(Object.getOwnPropertyDescriptor(Number.isFinite, "extra"));
console.log(Object.getOwnPropertyNames(array).join(","));
console.log(Object.getOwnPropertyNames(Object("abc")).join(","));
console.log(Object.getOwnPropertyNames(Number.isInteger).join(","));
const defined = {};
console.log(Object.defineProperty(defined, "default", {value: 4}) === defined);
show(Object.getOwnPropertyDescriptor(defined, "default"));
defined.default = 8;
console.log(defined.default);
console.log(delete defined.default);
Object.defineProperty(defined, "default", {value: 4});
try {
    Object.defineProperty(defined, "default", {value: 8});
} catch (error) {
    console.log(error.name);
}
const descriptor = Object.create({value: 1, enumerable: true});
descriptor.writable = true;
Object.defineProperty(defined, "mutable", descriptor);
defined.mutable = 5;
show(Object.getOwnPropertyDescriptor(defined, "mutable"));
Object.defineProperty(defined, "mutable", {writable: false});
console.log(Object.keys(defined).join(","));
Object.defineProperty(defined, "zero", {value: 0});
try {
    Object.defineProperty(defined, "zero", {value: -0});
} catch (error) {
    console.log(error.name);
}
Object.defineProperty(defined, "nan", {value: NaN});
Object.defineProperty(defined, "nan", {value: NaN});
show(Object.getOwnPropertyDescriptor(defined, "nan"));
const inherited = Object.create(defined);
inherited.default = 9;
console.log(inherited.default);
console.log(Object.hasOwn(inherited, "default"));
Object.defineProperty(Object.prototype, "fixtureReadOnly", {value: 2, configurable: true});
const literal = {fixtureReadOnly: 9};
console.log(literal.fixtureReadOnly);
console.log(delete Object.prototype.fixtureReadOnly);
let order = "";
const computed = {toString: function () { order += "key"; return "k"; }};
const ordered = {[computed]: (order += "value")};
console.log(ordered.k);
console.log(order);
