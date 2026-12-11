const array = [1, 2];
array.push = String;
console.log(array.push(5) === "5");
console.log(array.length);
array[1.5] = 7;
array[-1] = 8;
console.log(array[1.5] + array[-1]);

array.length = 1;
console.log(Object.keys(array).join(","));
array.length = "4";
console.log(array.length);
console.log(3 in array);
console.log(array[3]);

Array.prototype[2] = 42;
console.log(2 in array);
console.log(Object.hasOwn(array, 2));
console.log(array[2]);
array[2] = undefined;
console.log(array[2]);
array.length = 2;
console.log(array[2]);
delete Array.prototype[2];
