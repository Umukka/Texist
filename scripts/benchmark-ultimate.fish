#!/usr/bin/env fish

set -l script_dir (cd (dirname (status --current-filename)); and pwd)
exec bash "$script_dir/benchmark-ultimate.sh" $argv
