import { value } from "./shared.mjs";
console.log("lazy:start");
export const answer = await (value + 2);
console.log("lazy:end");
