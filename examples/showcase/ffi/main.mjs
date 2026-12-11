import { fib_fast, greet } from "rust:rust_math";
import { writeStdout } from "ferric:cli";

writeStdout(greet("FerricJS") + "\n");
writeStdout("rust-math fib_fast(50) = " + fib_fast(50) + "\n");
