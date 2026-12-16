#!/usr/bin/env bash
set -euo pipefail

sync_lockfile() {
    local branch=$1
    local script_dir
    script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
    python3 "$script_dir/sync-release-lock.py"
    if ! git diff --quiet -- Cargo.lock; then
        git config user.name 'github-actions[bot]'
        git config user.email '41898282+github-actions[bot]@users.noreply.github.com'
        git add Cargo.lock
        git commit -m 'chore: synchronize release workspace lockfile'
        git push origin "HEAD:refs/heads/$branch"
    fi
    printf 'head=%s\n' "$(git rev-parse HEAD)" >> "$GITHUB_OUTPUT"
}

verify_checks() {
    local pr=$1 branch=$2 head=$3 status runs
    # These are the GitHub Actions checks required by master branch protection.
    local required='(.name == "check" and .workflowName == "CI") or
                    (.name == "title" and .workflowName == "Commit style")'

    for ((attempt = 0; attempt < 90; attempt++)); do
        status=$(gh pr view "$pr" --json headRefOid,statusCheckRollup)
        if ! jq -e --arg head "$head" '.headRefOid == $head' <<< "$status" >/dev/null; then
            echo "::error::Release PR #$pr moved past $head. Rerun Release Please."
            return 1
        fi
        runs=$(gh run list --branch "$branch" --commit "$head" --event pull_request \
            --json workflowName,createdAt,status,conclusion)
        runs=$(jq '
            map(select(.workflowName == "CI" or .workflowName == "Commit style"))
            | group_by(.workflowName)
            | map(max_by(.createdAt))
        ' <<< "$runs")
        if jq -e '
            any(.[]; .conclusion == "action_required" or .status == "waiting")
        ' <<< "$runs" >/dev/null; then
            echo "::error::GitHub requires approval for release PR #$pr at $head. Select Approve workflows to run on the PR, then rerun this job."
            return 1
        fi
        if jq -e "
            [.statusCheckRollup[]? | select($required) | .name] | unique
            | . == [\"check\", \"title\"]
        " <<< "$status" >/dev/null; then
            echo "Required checks are attached to release PR #$pr at $head."
            return 0
        fi
        # GitHub can show a blocked workflow as a failed run with zero attached jobs.
        if [[ ${RELEASE_PR_TOKEN:-app} == github && $attempt -ge 6 ]] && jq -e '
            all(.[]; .status == "completed")
        ' <<< "$runs" >/dev/null; then
            echo "::error::GitHub did not attach the required checks to release PR #$pr at $head. Review the PR for Approve workflows to run, or configure the release GitHub App."
            return 1
        fi
        sleep 15
    done
    echo "::error::Release PR #$pr at $head did not receive both required checks (check and title). Review the pull request workflows and their approval status."
    return 1
}

validate_release_tag() {
    if [[ ! "$1" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
        echo "Expected a release tag in the form vMAJOR.MINOR.PATCH." >&2
        return 1
    fi
}

release_tag_object() {
    local tag=$1
    gh api "repos/{owner}/{repo}/git/ref/tags/$tag" |
        jq -cer --arg ref "refs/tags/$tag" '
            select(.ref == $ref) | .object
            | select((.type == "commit" or .type == "tag") and (.sha | test("^[a-f0-9]{40}$")))
        '
}

release_tag_commit() {
    local object=$1 sha type
    while [[ $(jq -er '.type' <<< "$object") == tag ]]; do
        sha=$(jq -er '.sha' <<< "$object")
        object=$(gh api "repos/{owner}/{repo}/git/tags/$sha" |
            jq -cer --arg sha "$sha" '
                select(.sha == $sha) | .object
                | select((.type == "commit" or .type == "tag") and (.sha | test("^[a-f0-9]{40}$")))
            ') || return 1
    done
    type=$(jq -er '.type' <<< "$object")
    [[ "$type" == commit ]] && jq -er '.sha' <<< "$object"
}

prepare_release() {
    local tag=$1 release id tag_object
    validate_release_tag "$tag"
    release=$(gh release view "$tag" --json databaseId,isDraft,isPrerelease,tagName)
    if ! id=$(jq -er --arg tag "$tag" '
        select(.tagName == $tag and .isDraft == true and .isPrerelease == false)
        | .databaseId
        | select(type == "number" and . > 0)
    ' <<< "$release"); then
        printf 'Expected a stable draft release for %s.\n' "$tag" >&2
        return 1
    fi
    if ! tag_object=$(release_tag_object "$tag" | jq -er '.sha'); then
        printf 'Missing or invalid Git reference refs/tags/%s.\n' "$tag" >&2
        return 1
    fi
    printf 'tag=%s\nid=%s\ntag_object=%s\n' "$tag" "$id" "$tag_object" >> "$GITHUB_OUTPUT"
}

verify_release_ci() {
    local tag=$1 commit=$2 run status conclusion url
    local endpoint="repos/{owner}/{repo}/actions/workflows/ci.yml/runs"
    while true; do
        if ! run=$(gh api --method GET "$endpoint" -f branch=master -f event=push \
            -f "head_sha=$commit" -F per_page=1 | jq -cer --arg commit "$commit" '
            .workflow_runs[0]
            | select(.head_sha == $commit and .head_branch == "master" and .event == "push")
        '); then
            printf 'No master push CI run found for %s (%s).\n' "$tag" "$commit" >&2
            return 1
        fi
        status=$(jq -er '.status' <<< "$run")
        url=$(jq -er '.html_url' <<< "$run")
        if [[ "$status" == completed ]]; then
            conclusion=$(jq -er '.conclusion' <<< "$run")
            if [[ "$conclusion" == success ]]; then
                printf 'Master push CI passed for %s (%s): %s\n' "$tag" "$commit" "$url"
                return 0
            fi
            printf 'Master push CI for %s concluded %s: %s\n' "$tag" "$conclusion" "$url" >&2
            return 1
        fi
        printf 'Waiting for master push CI for %s (%s): %s\n' "$tag" "$status" "$url"
        sleep 30 || return 1
    done
}

stable_release() {
    local api=$1 tag=$2 release
    if ! release=$(gh api "$api" | jq -cer --arg tag "$tag" '
        select(.tag_name == $tag and .prerelease == false and (.draft | type) == "boolean")
    '); then
        printf 'Release %s does not match %s.\n' "${api##*/}" "$tag" >&2
        return 1
    fi
    printf '%s\n' "$release"
}

publish_release() {
    local tag=$1 id=$2 expected_tag_object=$3 version tag_object tag_sha commit api release expected missing
    validate_release_tag "$tag"
    if [[ ! "$id" =~ ^[1-9][0-9]*$ ]]; then
        echo "Expected a numeric release ID." >&2
        return 1
    fi
    if ! tag_object=$(release_tag_object "$tag") ||
        [[ $(jq -er '.sha' <<< "$tag_object") != "$expected_tag_object" ]]; then
        printf 'Release tag moved or is unavailable: %s.\n' "$tag" >&2
        return 1
    fi
    api="repos/{owner}/{repo}/releases/$id"
    release=$(stable_release "$api" "$tag")
    if jq -e '.draft' <<< "$release" >/dev/null; then
        if ! commit=$(release_tag_commit "$tag_object"); then
            printf 'Cannot resolve the commit for %s.\n' "$tag" >&2
            return 1
        fi
        verify_release_ci "$tag" "$commit"
        release=$(stable_release "$api" "$tag")
    fi
    version=${tag#v}
    local packages=(
        "daedalus-$tag-x86_64-unknown-linux-gnu.tar.gz"
        "daedalus-$tag-aarch64-unknown-linux-gnu.tar.gz"
        "daedalus-$tag-aarch64-apple-darwin.tar.gz"
        "daedalus-$tag-x86_64-pc-windows-msvc.zip"
        "daedalus-$version-amd64.deb"
        "daedalus-$version-arm64.deb"
        "daedalus-$version-1-x86_64.pkg.tar.zst"
        "daedalus-$version-arm64.pkg"
        "daedalus-$version-x86_64.pkg"
        "daedalus-$version-x64.msi"
        "daedalus-ui-$version-linux-x86_64"
        "daedalus-ui-$version-linux-x86_64.api"
        "daedalus-ui-$version-linux-arm64"
        "daedalus-ui-$version-linux-arm64.api"
        "daedalus-ui-$version-macos-arm64"
        "daedalus-ui-$version-macos-arm64.api"
        "daedalus-ui-$version-macos-x86_64"
        "daedalus-ui-$version-macos-x86_64.api"
        "daedalus-ui-$version-windows-x86_64.exe"
        "daedalus-ui-$version-windows-x86_64.exe.api"
    )
    expected=$(printf '%s\n' "${packages[@]}" | jq -Rsc 'split("\n")[:-1] | map(., . + ".sha256")')
    missing=$(jq -r --argjson expected "$expected" '
        [.assets[] | select(.state == "uploaded" and (.size | type) == "number" and .size > 0) | .name]
        | ($expected - .)[]
    ' <<< "$release")
    if [[ -n "$missing" ]]; then
        printf 'Missing or unusable release assets for %s:\n%s\n' "$tag" "$missing" >&2
        return 1
    fi
    if jq -e '.draft' <<< "$release" >/dev/null; then
        if ! tag_sha=$(release_tag_object "$tag" | jq -er '.sha') || [[ "$tag_sha" != "$expected_tag_object" ]]; then
            printf 'Release tag moved or is unavailable: %s.\n' "$tag" >&2
            return 1
        fi
        # A recovered older release must not replace a newer release as latest.
        release=$(gh api --method PATCH "$api" -F draft=false -f make_latest=legacy)
    fi
    jq -er --arg tag "$tag" 'select(.tag_name == $tag and .draft == false) | .html_url' <<< "$release"
}

case "${1:-}" in
    sync) sync_lockfile "$2" ;;
    verify) verify_checks "$2" "$3" "$4" ;;
    prepare-release) prepare_release "$2" ;;
    publish-release) publish_release "$2" "$3" "$4" ;;
    *) echo "Usage: $0 sync BRANCH | verify PR BRANCH HEAD | prepare-release TAG | publish-release TAG ID TAG_OBJECT" >&2; exit 2 ;;
esac
