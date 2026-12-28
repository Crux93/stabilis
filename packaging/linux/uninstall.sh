#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Removes Stabilis. install.sh knows where everything is.
exec bash "$(dirname "$0")/install.sh" --uninstall "$@"
