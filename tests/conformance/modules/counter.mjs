import "./observer.mjs";

export function greeting() {
    return "hoisted across the cycle";
}
export let counter = 2;
export function increment() {
    counter++;
}
export default "entry";
