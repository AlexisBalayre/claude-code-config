# Review manifest

<!--
This project's own review rules. Every CI reviewer and validator reads this file from the
default branch, so a PR cannot change the rules it is reviewed under. A heading and comments
alone count as no manifest.

State each rule as an obligation, briefly: every line here is read by each reviewer. For
example, the security controls (each as the sanctioned form and what it replaces: the auth
guard a sensitive route uses, the input schema every endpoint has, where secrets are read,
what never reaches the logger), and what is not a finding in this project.

TODO(adapt): write this project's security controls below this comment, then delete this line.
-->
