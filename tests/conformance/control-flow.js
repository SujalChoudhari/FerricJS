let count = 0;
do {
    count++;
    if (count === 1) continue;
    console.log("do:" + count);
    if (count === 3) break;
} while (count < 9);
console.log("exit:" + count);

function key(value) {
    console.log("test:" + value);
    return value;
}
function choose(value) {
    switch (value) {
        case key(1):
            console.log("one");
        default:
            console.log("default");
        case key(2):
            console.log("two");
            break;
        case key(3):
            console.log("three");
    }
}
choose(1);
choose(2);
choose(99);

for (let turn = 0; turn < 3; turn++) {
    switch (turn) {
        case 0:
            try {
                continue;
            } finally {
                console.log("finally:continue");
            }
        case 1:
            try {
                break;
            } finally {
                console.log("finally:break");
            }
        default:
            console.log("last");
    }
    console.log("after:" + turn);
}

try {
    switch (1) {
        case value:
            break;
        case 1:
            let value = 3;
    }
} catch (error) {
    console.log(error.name);
}
