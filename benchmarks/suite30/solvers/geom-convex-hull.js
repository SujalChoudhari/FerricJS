// Andrew's Monotone Chain Convex Hull (quicksort + cross product)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const xs = [];
    const ys = [];
    for (let i = 0; i < lines.length; i++) {
        const p = lines[i].trim().split(" ");
        xs.push(Number(p[0]));
        ys.push(Number(p[1]));
    }
    return [xs, ys];
}

function lessPt(i, j, xs, ys) {
    if (xs[i] !== xs[j]) return xs[i] < xs[j];
    return ys[i] < ys[j];
}

function sortPts(lo, hi, order, xs, ys) {
    if (lo >= hi) return;
    const piv = order[(lo + hi) >> 1];
    let i = lo;
    let j = hi;
    while (i <= j) {
        while (lessPt(order[i], piv, xs, ys)) i++;
        while (lessPt(piv, order[j], xs, ys)) j--;
        if (i <= j) {
            const tmp = order[i];
            order[i] = order[j];
            order[j] = tmp;
            i++;
            j--;
        }
    }
    if (lo < j) sortPts(lo, j, order, xs, ys);
    if (i < hi) sortPts(i, hi, order, xs, ys);
}

function cross(o, a, b, xs, ys) {
    return (xs[a] - xs[o]) * (ys[b] - ys[o]) - (ys[a] - ys[o]) * (xs[b] - xs[o]);
}

function solve(data) {
    const xs = data[0];
    const ys = data[1];
    const n = xs.length;
    const order = new Array(n).fill(0);
    for (let i = 0; i < n; i++) order[i] = i;
    if (n > 1) sortPts(0, n - 1, order, xs, ys);

    const hull = [];
    for (let i = 0; i < n; i++) {
        const p = order[i];
        while (hull.length >= 2 && cross(hull[hull.length - 2], hull[hull.length - 1], p, xs, ys) <= 0) {
            hull.pop();
        }
        hull.push(p);
    }
    const lowerLen = hull.length + 1;
    for (let i = n - 2; i >= 0; i--) {
        const p = order[i];
        while (hull.length >= lowerLen && cross(hull[hull.length - 2], hull[hull.length - 1], p, xs, ys) <= 0) {
            hull.pop();
        }
        hull.push(p);
    }
    return hull.length - 1;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
