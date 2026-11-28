#!/usr/bin/env python3
import argparse
import json
import pathlib
import subprocess
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent

MUTANTS = [
    ("mut_persistence_off_by_one", "Fault persistence threshold off by one (accuse after 2 faulty frames instead of 3)"),
    ("mut_skip_crc", "Codec does not verify the CRC"),
    ("mut_mean_vote", "Sensor vote takes the mean instead of the mid-value"),
    ("mut_state_from_single_peer", "State snapshot accepted from a single peer instead of a majority"),
    ("mut_single_accuser_excludes", "One accusation is enough to exclude a member"),
    ("mut_no_relay_majority", "Quad input agreement skips the OM(1) relay vote"),
    ("mut_voter_first_come", "Actuator voter applies the first command it receives"),
    ("mut_clock_plain_average", "Clock sync averages all readings instead of the fault-tolerant midpoint"),
    ("mut_hash_skips_integrator", "State hash does not cover the integrator"),
    ("mut_admit_without_shadow", "Readmission without requiring matching shadow outputs"),
]


def campaign(binary, n, budget, jobs):
    with tempfile.NamedTemporaryFile(suffix=".json") as out:
        subprocess.run(
            [binary, "campaign", "--n", str(n), "--seeds", f"0..{budget}", "--jobs", str(jobs),
             "--stop-after", "1", "--json", out.name],
            stdout=subprocess.DEVNULL, check=False,
        )
        return json.load(open(out.name))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--budget", type=int, default=20000)
    ap.add_argument("--jobs", type=int, default=5)
    args = ap.parse_args()
    target = ROOT / "target" / "mutants"
    rows = []
    for feature, description in MUTANTS:
        subprocess.run(
            ["cargo", "build", "--release", "-q", "-p", "fcc-sim", "--features", f"fcc-core/{feature}",
             "--target-dir", str(target)],
            cwd=ROOT, check=True,
        )
        row = {"mutant": feature, "description": description}
        for n in (3, 4):
            r = campaign(str(target / "release" / "fcc-sim"), n, args.budget, args.jobs)
            row[f"n{n}"] = {
                "caught": r["violations"] > 0,
                "first_failing_seed": r["first_failing_seed"],
                "rule": r["first_violated_rule"],
            }
        rows.append(row)
        print(feature, row["n3"], row["n4"], flush=True)

    def cell(r):
        return f"caught at seed {r['first_failing_seed']} ({r['rule']})" if r["caught"] else "not caught"

    def cell3(row):
        return "n/a (no relay round)" if row["mutant"] == "mut_no_relay_majority" else cell(row["n3"])

    caught = sum(1 for r in rows if r["n3"]["caught"] or r["n4"]["caught"])
    lines = [
        f"Mutation check, budget {args.budget} seeds per configuration: {caught} of {len(rows)} mutants caught.",
        "",
        "| Planted bug | 3 replicas | 4 replicas |",
        "|---|---|---|",
    ]
    lines += [f"| {r['description']} (`{r['mutant']}`) | {cell3(r)} | {cell(r['n4'])} |" for r in rows]
    (ROOT / "results").mkdir(exist_ok=True)
    (ROOT / "results" / "mutation_check.md").write_text("\n".join(lines) + "\n")
    (ROOT / "results" / "mutation_check.json").write_text(json.dumps({"budget": args.budget, "mutants": rows}, indent=2) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
