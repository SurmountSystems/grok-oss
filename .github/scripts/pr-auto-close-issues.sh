#!/usr/bin/env bash
# Closing-keyword parser for this-repo #N references in a pull request body.
# Must stay in sync with .github/workflows/pr-auto-close-issues.yml
# (the github-script parser).
#
# PARSE_ONLY=1 prints unique issue numbers, one per line, numeric sort.
# Reads the body from the first file argument, or from stdin.
# This script never closes GitHub issues.
set -euo pipefail

if [[ "${PARSE_ONLY:-}" != "1" ]]; then
  echo "pr-auto-close-issues.sh only supports PARSE_ONLY=1 (print issue numbers). It never closes issues." >&2
  exit 2
fi

if [[ $# -gt 1 ]]; then
  echo "usage: PARSE_ONLY=1 $0 [body-file]" >&2
  exit 2
fi

if [[ $# -eq 1 ]]; then
  body=$(cat -- "$1")
else
  body=$(cat)
fi

# perl reads the body on stdin. Rules:
# - keywords: close|closes|closed|fix|fixes|fixed|resolve|resolves|resolved
# - case-insensitive, optional colon, this-repo #N
# - ignore owner/repo#N and fenced ``` code blocks
# - several #N after one keyword on the same line (Fixes #1, #2)
printf '%s' "$body" | perl -e '
use strict;
use warnings;

my $text = do { local $/; <STDIN> };
$text = "" unless defined $text;
$text =~ s/\r\n/\n/g;
$text =~ s/\r/\n/g;

sub strip_fences {
    my ($s) = @_;
    my $out = "";
    while ((my $idx = index($s, "```")) >= 0) {
        $out .= substr($s, 0, $idx);
        $s = substr($s, $idx + 3);
        my $end = index($s, "```");
        if ($end < 0) {
            return $out;
        }
        $s = substr($s, $end + 3);
    }
    return $out . $s;
}

my $stripped = strip_fences($text);
my %seen;
my $kw = qr/\b(?:close|closes|closed|fix|fixes|fixed|resolve|resolves|resolved)\b/i;

for my $line (split /\n/, $stripped) {
    while ($line =~ /$kw/g) {
        my $rest = substr($line, pos($line));
        $rest =~ s/^\s*:?\s*//;
        my $first = 1;
        while (length $rest) {
            if ($first) {
                $rest =~ s/^\s*//;
            } else {
                last unless $rest =~ s/^\s*(?:,|\band\b)\s*//;
            }
            $first = 0;
            if ($rest =~ s/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+#\d+//) {
                next;
            }
            if ($rest =~ s/^#(\d+)//) {
                $seen{$1} = 1;
                next;
            }
            last;
        }
    }
}

for my $n (sort { $a <=> $b } keys %seen) {
    print "$n\n";
}
'
