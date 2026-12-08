"use strict";

function mark(value) {
  console.log(value);
  return value;
}

function total(left, right) {
  if (left > right && mark(9999) === 0) {
    return 0;
  }
  return left * 2 + right;
}

const answer = total(mark(2), mark(3));
console.log(answer);
console.log(0 / 0);
console.log(1 / 0);
console.log(-0);
