import { seed } from "./cycle-a.mjs";
console.log("cycle:start");
export const input = await seed();
console.log("cycle:end");
