@echo off
rem 设置当前控制台为UTF-8编码
chcp 65001 >> nul

cargo run --package encoding_as_cli -- -d D:/_E/projects/rust/output_test
