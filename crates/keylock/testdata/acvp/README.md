# NIST ACVP vectors for SLH-DSA-SHAKE-256s

`src/acvp_tests.rs` runs these against the `slh-dsa` crate in the lockfile. Each file is pinned
there by its SHA-384.

## Source

- Repository: <https://github.com/usnistgov/ACVP-Server>, commit
  `c719d09ba78c58c8a2083f0967c23fafb2e088bc` (2026-12-01).
- Files: `gen-val/json-files/SLH-DSA-keyGen-FIPS205/internalProjection.json`,
  `gen-val/json-files/SLH-DSA-sigGen-FIPS205/internalProjection.json` and
  `gen-val/json-files/SLH-DSA-sigVer-FIPS205/internalProjection.json`. Each holds the inputs and
  the expected results.
- SHA-384 of the files as fetched:

  | File | SHA-384 |
  |---|---|
  | keyGen | `2cbcf2ec8b0da28e85edc80666558efedd88d324c8938f42388e7c3d8e579654ebcb8176dc512ce2cf56c954eecf643a` |
  | sigGen | `cf2f7382c5b37d84fd36b6c5347bf5e656a48c446146b4a0130dba1eb296a60ad0e454916dbafc147c362b0d0078b613` |
  | sigVer | `fe9716a16acf1ffa980266524cdaddf9cbcd071a3621aabf0d9df50be68204e308de4437f5abf32cb290c889c8ba4d60` |

## What was taken

Changed from NIST's files on 2026-12-10: only these SLH-DSA-SHAKE-256s test groups and cases were
kept. Nothing in a kept group or case was changed. The JSON was written again with two-space
indentation.

| File | Group (`tgId`) | Interface | Cases (`tcId`) |
|---|---|---|---|
| `keyGen.json` | 10 | | all 10: 91 to 100 |
| `sigGen.json` | 29 | external, pure, deterministic | all 7: 252 to 258 |
| `sigGen.json` | 36 | internal, deterministic | 309 |
| `sigGen.json` | 65 | external, pure, with additional randomness | 566 |
| `sigVer.json` | 29 | external, pure | 393, 394, 395, 396, 398, 399, 403, 405 |
| `sigVer.json` | 36 | internal | 497, 504 |

The pre-hash groups (HashSLH-DSA) are left out: nothing here uses them. sigGen keeps 9 of the
file's 28 SHAKE-256s cases that aren't pre-hash, because each signature takes a second or more in
a test build. The external interface is what rPGP and the recovery verifier call. sigVer keeps 10
cases: two valid signatures, and each way the file breaks one (R, the FORS part, the hypertree
part, too short, too long, a changed message).

## Licence

The vectors are NIST's. NIST's notice, from the repository's README, follows in full.

> NIST-developed software is provided by NIST as a public service. You may use, copy, and
> distribute copies of the software in any medium, provided that you keep intact this entire
> notice. You may improve, modify, and create derivative works of the software or any portion of
> the software, and you may copy and distribute such modifications or works. Modified works should
> carry a notice stating that you changed the software and should note the date and nature of any
> such change. Please explicitly acknowledge the National Institute of Standards and Technology as
> the source of the software.
>
> NIST-developed software is expressly provided "AS IS." NIST MAKES NO WARRANTY OF ANY KIND,
> EXPRESS, IMPLIED, IN FACT, OR ARISING BY OPERATION OF LAW, INCLUDING, WITHOUT LIMITATION, THE
> IMPLIED WARRANTY OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NON-INFRINGEMENT, AND DATA
> ACCURACY. NIST NEITHER REPRESENTS NOR WARRANTS THAT THE OPERATION OF THE SOFTWARE WILL BE
> UNINTERRUPTED OR ERROR-FREE, OR THAT ANY DEFECTS WILL BE CORRECTED. NIST DOES NOT WARRANT OR MAKE
> ANY REPRESENTATIONS REGARDING THE USE OF THE SOFTWARE OR THE RESULTS THEREOF, INCLUDING BUT NOT
> LIMITED TO THE CORRECTNESS, ACCURACY, RELIABILITY, OR USEFULNESS OF THE SOFTWARE.
>
> You are solely responsible for determining the appropriateness of using and distributing the
> software and you assume all risks associated with its use, including but not limited to the
> risks and costs of program errors, compliance with applicable laws, damage to or loss of data,
> programs or equipment, and the unavailability or interruption of operation. This software is not
> intended to be used in any situation where a failure could cause risk of injury or damage to
> property. The software developed by NIST employees is not subject to copyright protection within
> the United States.
