#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["matplotlib>=3.8"]
# ///
import csv
import pathlib
import subprocess

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.patches import Patch

ROOT = pathlib.Path(__file__).resolve().parent.parent

FAULTS = [
    (2.0, 1.5, 2, "restart(0)@2000000+1500000:r2#11", "replica 2 crashes,\nreboots 1.5 s later"),
    (6.0, 0.0, 0, "seu(150)@6000000+0:r0#12", "bit flip in replica 0's\ncontrol state"),
    (8.5, 2.0, 3, "byzantine(0)@8500000+2000000:r3#13", "replica 3 turns\nByzantine for 2 s"),
    (12.5, 1.5, 1, "hardover(1)@12500000+1500000:r1#14", "replica 1's sensor\ngoes hard-over"),
    (15.5, 1.5, 0, "partition(0)@15500000+1500000:r0#15", "replica 0 cut off\nthe network"),
]
SEED = 7

SURFACE, INK, INK2, MUTED, GRID, AXIS = "#fcfcfb", "#0b0b0b", "#52514e", "#898781", "#e1e0d9", "#c3c2b7"
BLUE, YELLOW, RED = "#2a78d6", "#eda100", "#e34948"

plt.rcParams.update({
    "font.family": "sans-serif", "font.size": 10, "text.color": INK, "axes.labelcolor": INK2,
    "axes.edgecolor": AXIS, "xtick.color": MUTED, "ytick.color": MUTED, "xtick.labelcolor": INK2,
    "ytick.labelcolor": INK2, "axes.facecolor": SURFACE, "figure.facecolor": SURFACE, "savefig.facecolor": SURFACE,
    "axes.spines.top": False, "axes.spines.right": False, "axes.grid": True, "grid.color": GRID, "grid.linewidth": 0.6,
})


def fault_sequence():
    trace = ROOT / "results" / "fault_sequence.csv"
    schedule = ";".join(f[3] for f in FAULTS)
    out = subprocess.run(
        ["cargo", "run", "--release", "-q", "-p", "fcc-sim", "--", "run", "--n", "4", "--seed", str(SEED),
         "--faults", schedule, "--trace", str(trace)],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout
    assert "OK: no invariant violated" in out, out
    rows = list(csv.DictReader(open(trace)))
    t = [float(r["t"]) for r in rows]
    col = lambda name: [float(r[name]) for r in rows]

    fig, (a_att, a_def, a_rep) = plt.subplots(
        3, 1, figsize=(10.5, 7.2), sharex=True, gridspec_kw={"height_ratios": [3.2, 1.6, 1.5], "hspace": 0.12})
    for start, dur, _, _, _ in FAULTS:
        for ax in (a_att, a_def, a_rep):
            ax.axvspan(start, start + max(dur, 0.04), color=GRID, alpha=0.55, lw=0, zorder=0)

    a_att.plot(t, col("ref_deg"), color=MUTED, lw=1.4, ls=(0, (4, 3)))
    a_att.plot(t, col("theta_deg"), color=BLUE, lw=2)
    a_att.set_ylim(-1.8, 3.35)
    a_att.set_yticks([-1, 0, 1, 2])
    a_att.set_ylabel("pitch attitude, deg")
    a_att.text(5.0, 1.47, "pitch attitude", color=INK, fontsize=9.5, va="bottom")
    a_att.text(11.9, -0.93, "commanded", color=INK2, fontsize=9.5, va="bottom")
    for i, (start, _, _, _, label) in enumerate(FAULTS):
        a_att.text(start + 0.06, 3.27 - 0.62 * (i % 2), label, fontsize=8.6, color=INK2, va="top", ha="left", linespacing=1.25)
    a_att.set_title(
        "Four replicas, five faults, one unstable vehicle: the actuator command equals the fault-free oracle's in all 1000 frames",
        fontsize=10.5, loc="left", color=INK, pad=10)

    a_def.plot(t, col("delta_deg"), color=BLUE, lw=1.6)
    a_def.set_ylim(-2.6, 2.6)
    a_def.set_ylabel("engine deflection, deg")

    dt = t[1] - t[0]
    for replica in range(4):
        def state(r):
            if int(r[f"mode{replica}"]) < 0:
                return RED
            return BLUE if int(r["voter_members"]) >> replica & 1 else YELLOW
        states = [state(r) for r in rows]
        start = 0
        for i in range(1, len(states) + 1):
            if i == len(states) or states[i] != states[start]:
                a_rep.broken_barh([(t[start] - dt / 2, t[i - 1] - t[start] + dt)], (replica - 0.36, 0.72),
                                  facecolor=states[start], edgecolor=SURFACE, lw=1.2)
                start = i
    a_rep.set_yticks(range(4), [f"replica {r}" for r in range(4)])
    a_rep.invert_yaxis()
    a_rep.grid(False)
    a_rep.set_xlabel("time, s")
    a_rep.set_xlim(0, 20)
    a_rep.legend(
        handles=[Patch(color=BLUE, label="in the actuator voter's membership"),
                 Patch(color=YELLOW, label="alive, voted out or re-integrating"), Patch(color=RED, label="down")],
        loc="upper center", bbox_to_anchor=(0.5, -0.38), ncol=3, frameon=False, fontsize=9, labelcolor=INK2)
    fig.savefig(ROOT / "docs" / "fault_sequence.png", dpi=170, bbox_inches="tight")
    print("wrote docs/fault_sequence.png")


def outage():
    path = ROOT / "results" / "outage.csv"
    if not path.exists():
        subprocess.run(["cargo", "run", "--release", "-q", "-p", "fcc-sim", "--", "outage", "--csv", str(path)],
                       cwd=ROOT, check=True, capture_output=True)
    rows = list(csv.DictReader(open(path)))
    z = [float(r["z0_deg"]) for r in rows]
    analytic = [float(r["analytic_s"]) for r in rows]
    simulated = [float(r["simulated_s"]) for r in rows]
    fig, ax = plt.subplots(figsize=(6.4, 4.0))
    ax.plot(z, analytic, color=MUTED, lw=1.6)
    ax.plot(z, simulated, color=BLUE, lw=0, marker="o", ms=7, mec=SURFACE, mew=1.5)
    ax.text(z[1] + 0.25, analytic[1] + 0.05, "analytic bound\n(unstable mode reaches the edge\nof the recoverable region)",
            fontsize=9, color=INK2, va="bottom")
    ax.text(z[4] + 0.2, simulated[4] + 0.1, "closed-loop simulation\n(longest outage survived)", fontsize=9, color=INK, va="bottom")
    ax.set_xlabel("unstable-mode coordinate |z| when the outage begins, deg")
    ax.set_ylabel("tolerable control outage, s")
    ax.set_xlim(0, 7)
    ax.set_ylim(0, 2.6)
    ax.set_title("How long can the actuator command be frozen?", fontsize=10.5, loc="left", color=INK)
    fig.savefig(ROOT / "docs" / "outage.png", dpi=170, bbox_inches="tight")
    print("wrote docs/outage.png")


if __name__ == "__main__":
    fault_sequence()
    outage()
