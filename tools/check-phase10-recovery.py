"""Verify three regular reopens of one owned, seeded Rustriva profile."""

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bench"))
from phase10_compare import main


if __name__ == "__main__":
    sys.exit(main(default_mode="recovery"))
