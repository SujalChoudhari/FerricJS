console.log("waiting:start");
export const answer = await Promise.resolve(7).then(value => {
    console.log("waiting:job");
    return value;
});
console.log("waiting:end");
