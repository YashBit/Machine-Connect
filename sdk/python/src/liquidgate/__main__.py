"""`python -m liquidgate …`, the same as the `liquidgate` command."""

import sys

from .cli import main

sys.exit(main())
