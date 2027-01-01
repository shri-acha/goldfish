"""Internal worker embedded in the Goldfish CLI. Operates on committed HEAD."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory


def run(root, *args, **kwargs):
    return subprocess.check_output(args, cwd=root, **kwargs).decode().strip()


def rewrite(path, rule, change_id, expected):
    from polyglot_piranha import PiranhaArguments, Rule, RuleGraph, execute_piranha

    original = path.read_bytes()
    graph = RuleGraph(rules=[Rule(name=change_id, query=rule['query'],
                                 replace_node=rule['replace_node'], replace=rule['replace'])], edges=[])
    results = execute_piranha(PiranhaArguments(language=rule['language'], code_snippet=original.decode(),
                                              rule_graph=graph, cleanup_comments=False))
    if len(results) != 1 or len(results[0].rewrites) != expected:
        raise ValueError(f'{path}: expected one Piranha rewrite per marker ({expected})')

    # Piranha reports offsets against successive revisions. Verify that every edit
    # starts on the line after a marker, even when deletion includes leading whitespace.
    data = original
    marker = re.compile(rb'\s*(?:#|//|--)\s*goldfish:compat\s+' + re.escape(change_id.encode()) + rb'\s*')
    used = set()
    for edit in results[0].rewrites:
        match = edit.p_match
        start, end = match.range.start_byte, match.range.end_byte
        snippet = data[start:end]
        code = start + len(snippet) - len(snippet.lstrip())
        before = data[:code].split(b'\n')
        if (snippet != match.matched_string.encode() or len(before) < 2
                or not marker.fullmatch(before[-2]) or not snippet.strip()):
            raise ValueError(f'{path}: rule matched outside the marked fallback')
        ordinal = sum(bool(marker.fullmatch(line)) for line in before[:-1])
        if ordinal in used:
            raise ValueError(f'{path}: multiple rewrites at one marker')
        used.add(ordinal)
        data = data[:start] + edit.replacement_string.encode() + data[end:]
    if data != results[0].content.encode() or data == original:
        raise ValueError(f'{path}: cannot verify the Piranha edit ranges')
    lines = data.splitlines(keepends=True)
    if sum(bool(marker.fullmatch(line)) for line in lines) != expected:
        raise ValueError(f'{path}: rewrite changed marker comments')
    path.write_bytes(b''.join(line for line in lines if not marker.fullmatch(line)))


def propose(root, work, binary, target, date_args, base, branch, candidate):
    change_id = candidate['id']
    config = work / '.goldfish' / 'piranha' / f'{change_id}.toml'
    counted = candidate.get('counted_markers', 0)
    if counted and counted != len(candidate['locations']):
        print(f'{change_id}: mixed plain and counted markers; skipping')
        return
    if not counted and not config.exists():
        print(f'{change_id}: no removal recipe; skipping')
        return
    import tomlkit
    policy_path = work / 'goldfish.toml'
    policy = tomlkit.parse(policy_path.read_text())
    change = next(entry for entry in policy['change'] if entry['id'] == change_id)
    if change['kind'] == 'external-consumer' and not change.get('retirement_evidence'):
        print(f'{change_id}: waiting for retirement_evidence; skipping')
        return
    if not candidate['locations']:
        raise ValueError(f'{change_id}: no marked source to rewrite')
    retire = [binary, 'retire', change_id, '--target', target, *date_args]
    if counted:
        retire.append('--remove')
    else:
        rule = tomlkit.parse(config.read_text())
        files = {}
        for location in candidate['locations']:
            path = work / location.rsplit(':', 1)[0]
            files[path] = files.get(path, 0) + 1
        for path, count in files.items():
            rewrite(path, rule, change_id, count)
    subprocess.run(retire, cwd=work, stdout=subprocess.DEVNULL, check=True)
    run(work, 'git', 'add', '-u')
    # Only the staged proposal may be published, even if a fixture hook writes files.
    tree = run(work, 'git', 'write-tree')
    env = {k: v for k, v in os.environ.items() if k not in ('GH_TOKEN', 'GITHUB_TOKEN')}
    subprocess.run([binary, 'check', '--base', base, '--target', target], cwd=work, env=env, check=True)
    if tree != run(work, 'git', 'write-tree') or run(work, 'git', 'diff', '--name-only'):
        raise ValueError('verification modified the proposed patch')
    if branch is None:
        subprocess.run(['git', 'diff', '--cached'], cwd=work, check=True)
        return

    head = f'goldfish/retire-{change_id}'
    origin = run(root, 'git', 'remote', 'get-url', 'origin')
    if origin.startswith('git@') and ':' in origin:
        host, slug = origin[4:].split(':', 1)
        origin = f'https://{host}/{slug}'
    repo = run(root, 'gh', 'repo', 'view', origin.removesuffix('.git'),
               '--json', 'nameWithOwner', '--jq', '.nameWithOwner')
    existing = run(root, 'gh', 'pr', 'list', '--repo', repo, '--head', head, '--base', branch,
                   '--state', 'all', '--json', 'url', '--jq', '.[].url')
    if existing:
        print(existing)
        return
    title = f'Retire {change_id} in {target}'
    ref = f'refs/heads/{head}'
    if run(root, 'git', 'ls-remote', '--heads', 'origin', ref):
        # Resume a push whose PR creation failed, but never adopt unrelated work.
        run(root, 'git', 'fetch', 'origin', ref)
        if (run(root, 'git', 'rev-parse', 'FETCH_HEAD^{tree}') != tree
                or run(root, 'git', 'show', '-s', '--format=%P', 'FETCH_HEAD') != base):
            raise ValueError(f'{head} already exists with different contents or base')
    else:
        run(work, 'git', '-c', 'user.name=Goldfish', '-c', 'user.email=goldfish@users.noreply.github.com',
            'commit', '-m', title)
        commit = run(work, 'git', 'rev-parse', 'HEAD')
        run(root, 'git', 'fetch', '--no-write-fetch-head', work, commit)
        run(root, 'git', 'push', f'--force-with-lease={ref}:', 'origin', f'{commit}:{ref}')
    print(run(root, 'gh', 'pr', 'create', '--repo', repo, '--base', branch, '--head', head,
              '--draft', '--title', title, '--body', f"{change['reason']}\n\nGoldfish retirement check passed against {base}."))


def main(binary, target, as_of, branch=None):
    root = Path.cwd()
    base = run(root, 'git', 'rev-parse', 'HEAD')
    if branch is not None:
        run(root, 'git', 'check-ref-format', '--branch', branch)
        remote = run(root, 'git', 'ls-remote', '--heads', 'origin', f'refs/heads/{branch}')
        if remote.split()[:1] != [base]:
            raise ValueError(f'HEAD must be the current tip of origin/{branch}')
    with TemporaryDirectory() as temp:
        work = Path(temp) / 'repo'
        run(root, 'git', 'clone', '--quiet', '--no-hardlinks', '--no-checkout', root, work)
        run(work, 'git', 'checkout', '--quiet', '--detach', base)
        date_args = ['--as-of', as_of] if as_of else []
        queue = json.loads(run(work, binary, 'status', '--target', target, '--review-only', '--json', *date_args))
        target = queue['target']
        date_args = ['--as-of', queue['as_of']] if 'as_of' in queue else []
        if not queue['changes']:
            print(f'No fallbacks are due for removal review at {target}.')
        for candidate in queue['changes']:
            # Start each proposal at the same commit in a fresh disposable checkout.
            with TemporaryDirectory(dir=temp) as checkout:
                path = Path(checkout)
                run(work, 'git', 'clone', '--quiet', '--local', work, path)
                propose(root, path, binary, target, date_args, base, branch, candidate)


if __name__ == '__main__':
    try:
        main(*sys.argv[1:])
    except (ValueError, KeyError, ImportError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f'goldfish removal-prs: {error}')
