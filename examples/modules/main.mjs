import { count, increment } from "./bridge.mjs";

export function twice(value) {
  return value * 2;
}

increment();
console.log("live binding:", count);
console.error("diagnostic:", "example");
Promise.resolve().then(() => console.log("promise:", count));
Promise.reject(new Error("standalone ignores detached rejections in this preview"));
