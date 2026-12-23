"""Makes every picture of the README in docs/readme/. See common.py for what it needs.

    python scripts/readme/make_all.py
"""

import sys

sys.dont_write_bytecode = True  # before the other scripts are imported

import buttons
import check
import explainer
import header
import language
import models
import pictures
import walk

for part in (header, buttons, explainer, walk, models, pictures, language):
    part.build()
problems = check.check()
if problems:
    sys.exit("\n".join(problems))
