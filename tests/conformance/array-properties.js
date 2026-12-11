const array = [1, 2];
array.push = String;
console.log(array.push(5) === "5");
console.log(array.length);
array[1.5] = 7;
array[-1] = 8;
console.log(array[1.5] + array[-1]);
