console.log("start");
let turn = 0;
async function value(initial) {
    turn++;
    console.log("before await:" + turn);
    const awaited = await initial;
    console.log("after await:" + awaited);
    return awaited + 1;
}
const result = value(3);
result.then(value => console.log("done:" + value));
Promise.resolve(1).then(value => console.log("promise:" + value));

const settled = new Promise((resolve, reject) => {
    resolve(7);
    reject("ignored");
});
console.log(Promise.resolve(settled) === settled);
settled.then(value => Promise.resolve(value + 1))
    .then(value => console.log("adopted:" + value));

const failure = async () => {
    try {
        await Promise.reject("broken");
    } catch (error) {
        console.log(error);
        throw "rethrown";
    } finally {
        const cleanup = await "cleanup";
        console.log(cleanup);
    }
};
failure().catch(error => console.log(error));

const later = new Promise(resolve => {
    Promise.resolve().then(() => resolve(9));
});
const pending = async function (value) {
    const answer = await value;
    console.log("pending:" + answer);
    return answer + 1;
};
pending(later).then(value => console.log("pending done:" + value));
console.log("end");

const thenable = {then: resolve => resolve("thenable")};
Promise.resolve(thenable).then(value => console.log(value));
const ordinary = {then: () => 42};
console.log(ordinary.then());
