#!/bin/sh
# Run with the Piranha dependencies installed and an absolute Goldfish binary path.
set -eu
goldfish=${1:?expected a path to the goldfish binary}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
git init -q -b main "$tmp/project"
cd "$tmp/project"
git config user.name test
git config user.email test@example.com
cat >goldfish.toml <<'EOF'
releases = ["1.1", "1.2", "1.3"]
[upgrade]
window = 2
release_unit = "minor"
allow_skipped_releases = true
[compat]
require_marker = true
require_eager_migration = true
[[change]]
id = "old-name"
kind = "external-consumer"
introduced = "1.2"
last_legacy_writer = "1.1"
reason = "Older clients use the old name."
retirement_evidence = "https://example.com/sign-off"
EOF
mkdir -p .goldfish/piranha
cat >.goldfish/piranha/old-name.toml <<'EOF'
language = "python"
query = "cs if legacy():\n    return older()"
replace_node = "*"
replace = ""
EOF
cat >app.py <<'EOF'
def f():
    # goldfish:compat old-name
    if legacy():
        return older()
    return newer()
EOF
git add . && git commit -qm fixture
"$goldfish" removal-prs --target 1.3 | grep 'No fallbacks'
"$goldfish" removal-prs --target 1.4.2+42 >"$tmp/preview"
grep '^-    if legacy():' "$tmp/preview"
grep '^+retired = "1.4.0"' "$tmp/preview"
test -z "$(git status --porcelain)"

# A planned date flows from the review queue through retirement and verification.
sed 's/^window = 2$/window_days = 2/' goldfish.toml >policy.tmp
cat >>policy.tmp <<'EOF'
[release_dates]
"1.1" = "2024-02-28"
"1.2" = "2024-02-29"
"1.3" = "2024-03-01"
EOF
mv policy.tmp goldfish.toml
git add goldfish.toml && git commit -qm 'Track publication dates'
"$goldfish" removal-prs --target 1.4 --as-of 2024-03-01 | grep 'No fallbacks'
"$goldfish" removal-prs --target 1.4 --as-of 2024-03-02 >"$tmp/timed-preview"
grep '^+retired = "1.4.0"' "$tmp/timed-preview"
grep '^+"1.4.0" = "2024-03-02"' "$tmp/timed-preview"
test -z "$(git status --porcelain)"

git clone -q --bare . "$tmp/origin"
git remote add origin "$tmp/origin"
mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'EOF'
#!/bin/sh
case "$1 $2" in
  'repo view') echo owner/project ;;
  'pr list') test ! -f "$PR_STUB" || cat "$PR_STUB" ;;
  'pr create') test -f "$PR_STUB.ready" || exit 1; echo pr-url >"$PR_STUB" ;;
  *) exit 2 ;;
esac
EOF
chmod +x "$tmp/bin/gh"
export PATH="$tmp/bin:$PATH" PR_STUB="$tmp/pr"
publish() { "$goldfish" removal-prs --target 1.4 --publish --base-branch main; }
if publish; then exit 1; fi
touch "$PR_STUB.ready"
publish
publish | grep pr-url
git fetch -q origin refs/heads/goldfish/retire-old-name
test "$(git show FETCH_HEAD:app.py)" = 'def f():
    return newer()'
git status --porcelain | grep . && exit 1

sed 's/if legacy():/if unknown():/' app.py >other.py
mv other.py app.py
git commit -qam 'Recipe no longer matches'
if "$goldfish" removal-prs --target 1.4; then exit 1; fi

# Mixed marker styles are skipped even when a recipe exists.
"$goldfish" mark old-name --at app.py:2 --lines 2
printf '# goldfish:compat old-name\nold()\n' >other.py
git add app.py other.py && git commit -qm 'Mix marker styles'
"$goldfish" removal-prs --target 1.4 | grep 'mixed plain and counted markers; skipping'

# Counted markers use Goldfish directly and need no recipe.
git rm .goldfish/piranha/old-name.toml other.py
git commit -qm 'Use counted removal'
"$goldfish" removal-prs --target 1.4 >"$tmp/counted-preview"
grep '^-    if unknown():' "$tmp/counted-preview"
grep '^+retired = "1.4.0"' "$tmp/counted-preview"
test -z "$(git status --porcelain)"
