"""``python -m spiderlily`` dispatches to the builder CLI.

Running the package as a module gives the Layer 2 rule-builder entrypoint.
(The builder module itself, ``spiderlily.builder``, is the real entrypoint;
this wrapper avoids the ``runpy`` "found in sys.modules" warning by
re-executing the module directly rather than via ``-m`` re-import.)
"""

import sys
from spiderlily import builder

raise SystemExit(builder.main(sys.argv[1:]))
