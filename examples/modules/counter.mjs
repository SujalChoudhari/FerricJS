import { twice } from "./main.mjs";

let count = 0;
function increment() {
  count = twice(count + 1);
}
console.log("counter initialized");
export { count, increment };
