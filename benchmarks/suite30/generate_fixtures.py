#!/usr/bin/env python3
"""Generate deterministic small and stress fixtures for the 30-problem algorithmic suite."""

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent
FIXTURES = ROOT / "fixtures"


def write_fixture(slug: str, kind: str, content: str):
    d = FIXTURES / slug
    d.mkdir(parents=True, exist_ok=True)
    p = d / f"{kind}.txt"
    p.write_text(content.rstrip("\n") + "\n")
    return str(p.relative_to(ROOT))


def lcg(seed):
    x = seed
    while True:
        x = (x * 1664525 + 1013904223) & 0xFFFFFFFF
        yield x


def gen_dp_knapsack():
    def make(n, cap, seed):
        r = lcg(seed)
        lines = [str(cap)]
        for _ in range(n):
            w = (next(r) % 50) + 1
            v = (next(r) % 200) + 10
            lines.append(f"{w} {v}")
        return "\n".join(lines)
    return make(10, 50, 1), make(300, 1500, 42)


def gen_dp_lcs():
    def make(n, m, seed):
        r = lcg(seed)
        a = "".join(chr(97 + (next(r) % 6)) for _ in range(n))
        b = "".join(chr(97 + (next(r) % 6)) for _ in range(m))
        return f"{a}\n{b}"
    return make(20, 20, 2), make(500, 500, 99)


def gen_dp_edit_dist():
    def make(n, m, seed):
        r = lcg(seed)
        a = "".join(chr(97 + (next(r) % 8)) for _ in range(n))
        b = "".join(chr(97 + (next(r) % 8)) for _ in range(m))
        return f"{a}\n{b}"
    return make(15, 18, 3), make(450, 450, 77)


def gen_dp_lis():
    def make(n, seed):
        r = lcg(seed)
        return " ".join(str(next(r) % 100000) for _ in range(n))
    return make(30, 4), make(20000, 123)


def gen_dp_coin_change():
    small = "10\n1 2 5"
    stress = "8000\n1 2 5 10 20 50 100 200 500 1000"
    return small, stress


def gen_dp_matrix_chain():
    def make(n, seed):
        r = lcg(seed)
        return " ".join(str((next(r) % 50) + 5) for _ in range(n + 1))
    return make(6, 5), make(110, 88)


def gen_dp_tsp():
    def make(n, seed):
        r = lcg(seed)
        mat = [[0] * n for _ in range(n)]
        for i in range(n):
            for j in range(i + 1, n):
                w = (next(r) % 90) + 10
                mat[i][j] = w
                mat[j][i] = w
        return "\n".join(" ".join(str(x) for x in row) for row in mat)
    return make(6, 6), make(15, 55)


def gen_dp_rod_cutting():
    def make(n, seed):
        r = lcg(seed)
        return " ".join(str(i * 3 + (next(r) % 10)) for i in range(1, n + 1))
    return make(20, 7), make(2000, 66)


def gen_dp_palindrome_part():
    def make(n, seed):
        r = lcg(seed)
        return "".join(chr(97 + (next(r) % 4)) for _ in range(n))
    return make(30, 8), make(1500, 111)


def gen_dp_subset_sum():
    def make(n, target, seed):
        r = lcg(seed)
        nums = " ".join(str((next(r) % 80) + 1) for _ in range(n))
        return f"{target}\n{nums}"
    return make(12, 50, 9), make(200, 5000, 222)


def gen_dp_egg_drop():
    return "2 100", "12 1000000000"


def gen_dp_wildcard():
    def make(n, seed):
        r = lcg(seed)
        s = "".join(chr(97 + (next(r) % 4)) for _ in range(n))
        p = "".join("*" if i % 17 == 0 else ("?" if i % 11 == 0 else s[i]) for i in range(0, n, 1))
        return f"{s}\n{p}"
    return make(30, 10), make(400, 333)


def gen_graph_dijkstra():
    def make(n, m, seed):
        r = lcg(seed)
        lines = [str(n)]
        for i in range(1, n):
            lines.append(f"{i - 1} {i} {(next(r) % 20) + 1}")
        for _ in range(m - (n - 1)):
            u = next(r) % n
            v = next(r) % n
            if u != v:
                lines.append(f"{u} {v} {(next(r) % 100) + 1}")
        return "\n".join(lines)
    return make(20, 60, 11), make(2000, 12000, 444)


def gen_graph_floyd():
    def make(n, seed):
        r = lcg(seed)
        mat = [[0 if i == j else (next(r) % 100) + 1 for j in range(n)] for i in range(n)]
        return "\n".join(" ".join(str(x) for x in row) for row in mat)
    return make(10, 12), make(150, 555)


def gen_graph_bellman():
    def make(n, m, seed):
        r = lcg(seed)
        lines = [str(n)]
        for i in range(1, n):
            lines.append(f"{i - 1} {i} {(next(r) % 20) + 1}")
        for _ in range(m - (n - 1)):
            u = next(r) % n
            v = next(r) % n
            if u != v:
                lines.append(f"{u} {v} {(next(r) % 50) + 1}")
        return "\n".join(lines)
    return make(20, 60, 13), make(400, 4000, 666)


def gen_graph_kruskal():
    def make(n, m, seed):
        r = lcg(seed)
        lines = [str(n)]
        for i in range(1, n):
            lines.append(f"{i - 1} {i} {(next(r) % 100) + 1}")
        for _ in range(m - (n - 1)):
            u = next(r) % n
            v = next(r) % n
            if u != v:
                lines.append(f"{u} {v} {(next(r) % 1000) + 1}")
        return "\n".join(lines)
    return make(20, 60, 14), make(2000, 12000, 777)


def gen_graph_topo_dag():
    def make(n, m, seed):
        r = lcg(seed)
        lines = [str(n)]
        for _ in range(m):
            u = next(r) % (n - 1)
            v = u + 1 + (next(r) % (n - 1 - u))
            lines.append(f"{u} {v} {(next(r) % 50) + 1}")
        return "\n".join(lines)
    return make(30, 80, 15), make(4000, 20000, 888)


def gen_graph_scc():
    def make(n, m, seed):
        r = lcg(seed)
        lines = [str(n)]
        for _ in range(m):
            u = next(r) % n
            v = next(r) % n
            lines.append(f"{u} {v}")
        return "\n".join(lines)
    return make(30, 90, 16), make(2500, 12000, 999)


def gen_str_kmp():
    def make(n, m, seed):
        r = lcg(seed)
        t = "".join(chr(97 + (next(r) % 3)) for _ in range(n))
        p = "".join(chr(97 + (next(r) % 3)) for _ in range(m))
        return f"{t}\n{p}"
    return make(100, 4, 17), make(150000, 12, 1010)


def gen_str_z_algo():
    def make(n, seed):
        r = lcg(seed)
        return "".join(chr(97 + (next(r) % 3)) for _ in range(n))
    return make(100, 18), make(150000, 1111)


def gen_str_rabin_karp():
    def make(n, m, seed):
        r = lcg(seed)
        t = "".join(chr(97 + (next(r) % 3)) for _ in range(n))
        p = t[10:10 + m]
        return f"{t}\n{p}"
    return make(100, 5, 19), make(100000, 16, 1212)


def gen_str_anagram_groups():
    def make(n, seed):
        r = lcg(seed)
        words = []
        for _ in range(n):
            w = "".join(chr(97 + (next(r) % 6)) for _ in range(8))
            words.append(w)
        return "\n".join(words)
    return make(50, 20), make(5000, 1313)


def gen_num_sieve():
    return "100", "500000"


def gen_num_matpow():
    def make(k, p, seed):
        r = lcg(seed)
        lines = [f"{k} {p}"]
        for _ in range(k):
            lines.append(" ".join(str((next(r) % 10) + 1) for _ in range(k)))
        return "\n".join(lines)
    return make(4, 10, 21), make(16, 1000000000, 1414)


def gen_num_gcd_sum():
    return "50", "4000"


def gen_num_modexp():
    def make(n, seed):
        r = lcg(seed)
        lines = []
        for _ in range(n):
            b = (next(r) % 10000) + 2
            e = (next(r) % 1000000) + 1
            m = (next(r) % 10000) + 3
            lines.append(f"{b} {e} {m}")
        return "\n".join(lines)
    return make(20, 22), make(20000, 1515)


def gen_search_nqueens():
    return "8", "12"


def gen_search_sudoku():
    p1 = "530070000600195000098000060800060003400803001700020006060000280000419005000080079"
    p2 = "800000000003600000070090200050007000000045700000100030001000068008500010090000400"
    return p1, "\n".join([p1, p2] * 5)


def gen_sim_life():
    def make(rows, cols, gens, seed):
        r = lcg(seed)
        lines = [f"{rows} {cols} {gens}"]
        for _ in range(rows):
            lines.append("".join("#" if (next(r) & 3) == 0 else "." for _ in range(cols)))
        return "\n".join(lines)
    return make(16, 16, 10, 23), make(100, 100, 60, 1616)


def gen_geom_convex_hull():
    def make(n, seed):
        r = lcg(seed)
        lines = []
        for _ in range(n):
            x = (next(r) % 20001) - 10000
            y = (next(r) % 20001) - 10000
            lines.append(f"{x} {y}")
        return "\n".join(lines)
    return make(30, 24), make(8000, 1717)


GENERATORS = {
    "dp-knapsack": gen_dp_knapsack,
    "dp-lcs": gen_dp_lcs,
    "dp-edit-dist": gen_dp_edit_dist,
    "dp-lis": gen_dp_lis,
    "dp-coin-change": gen_dp_coin_change,
    "dp-matrix-chain": gen_dp_matrix_chain,
    "dp-tsp": gen_dp_tsp,
    "dp-rod-cutting": gen_dp_rod_cutting,
    "dp-palindrome-part": gen_dp_palindrome_part,
    "dp-subset-sum": gen_dp_subset_sum,
    "dp-egg-drop": gen_dp_egg_drop,
    "dp-wildcard": gen_dp_wildcard,
    "graph-dijkstra": gen_graph_dijkstra,
    "graph-floyd": gen_graph_floyd,
    "graph-bellman": gen_graph_bellman,
    "graph-kruskal": gen_graph_kruskal,
    "graph-topo-dag": gen_graph_topo_dag,
    "graph-scc": gen_graph_scc,
    "str-kmp": gen_str_kmp,
    "str-z-algo": gen_str_z_algo,
    "str-rabin-karp": gen_str_rabin_karp,
    "str-anagram-groups": gen_str_anagram_groups,
    "num-sieve": gen_num_sieve,
    "num-matpow": gen_num_matpow,
    "num-gcd-sum": gen_num_gcd_sum,
    "num-modexp": gen_num_modexp,
    "search-nqueens": gen_search_nqueens,
    "search-sudoku": gen_search_sudoku,
    "sim-life": gen_sim_life,
    "geom-convex-hull": gen_geom_convex_hull,
}


def main():
    manifest = {}
    for slug, fn in GENERATORS.items():
        small, stress = fn()
        manifest[slug] = {
            "small": write_fixture(slug, "small", small),
            "stress": write_fixture(slug, "stress", stress),
        }
    (ROOT / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Generated {len(manifest)} fixture pairs in {FIXTURES}")


if __name__ == "__main__":
    main()
