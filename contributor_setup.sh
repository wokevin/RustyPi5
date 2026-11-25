#!/usr/bin/env bash
set -e

if [ "$(basename "$0")" = "devtool" ]; then
    exec python3 "$(dirname "$0")/utils/devtool.py" "$@"
fi

# Install the repository's hooks and local Node and misspell dependencies.
git config core.hooksPath .githooks

if ! command -v python3 &> /dev/null
then
    echo "'python3' could not be found. Please install Python 3."
    exit 1
fi

#
# Python host tools
#
python3 -m pip install -r requirements.txt

#
# NPM
#
if ! command -v npm &> /dev/null
then
    echo "'npm' could not be found. Please install it."
    exit 1
fi
npm install --save-dev --save-exact prettier

#
# Misspell
#
if ! command -v curl &> /dev/null
then
    echo "'curl' could not be found. Please install it."
    exit 1
fi
curl -L -o ./install-misspell.sh https://raw.githubusercontent.com/client9/misspell/master/install-misspell.sh
sh ./install-misspell.sh -b .vendor
rm install-misspell.sh
