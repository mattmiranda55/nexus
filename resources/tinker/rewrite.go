// Turns a snippet into a Go program that runs it inside a project's application.
//
// Nexus runs this with `go run` in the project's directory, with the snippet on standard input:
//
//	rewrite.go <runner.go> <package of bootstrap> [-no-value]
//
// It prints the program. Only the standard library is used, so it runs with any project's Go.
package main

import (
	"bytes"
	"fmt"
	"go/ast"
	"go/parser"
	"go/token"
	"io"
	"os"
	"os/exec"
	"sort"
	"strconv"
	"strings"
)

func main() {
	if err := run(os.Args[1], os.Args[2], len(os.Args) > 3); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run(runnerPath, bootstrap string, noValue bool) error {
	runner, err := os.ReadFile(runnerPath)
	if err != nil {
		return err
	}
	input, err := io.ReadAll(os.Stdin)
	if err != nil {
		return err
	}

	imports, code := splitImports(string(input))
	body, unresolved, err := rewrite(code, noValue)
	if err != nil {
		return err
	}
	for _, name := range imported(imports) {
		delete(unresolved, name)
	}
	found, err := findPackages(unresolved)
	if err != nil {
		return err
	}
	imports = append(imports, found...)

	// The runner's own imports have names no snippet uses, so importing a package twice is fine...
	program := strings.NewReplacer(
		"/* BOOTSTRAP */", strconv.Quote(bootstrap),
		"/* IMPORTS */", strings.Join(imports, "\n"),
		"/* SNIPPET */", body,
	).Replace(string(runner))
	_, err = os.Stdout.WriteString(program)

	return err
}

// splitImports takes the import declarations off the top of a snippet, leaving their lines blank so
// the compiler's line numbers stay those of the editor.
func splitImports(input string) (specs []string, code string) {
	files := token.NewFileSet()
	const header = "package p;"
	file, err := parser.ParseFile(files, "", header+input, parser.ImportsOnly)
	if err != nil || len(file.Decls) == 0 {
		return nil, input
	}
	end := files.Position(file.Decls[len(file.Decls)-1].End()).Offset - len(header)
	for _, spec := range file.Imports {
		text := spec.Path.Value
		if spec.Name != nil {
			text = spec.Name.Name + " " + text
		}
		specs = append(specs, "import "+text)
	}

	rest := strings.TrimPrefix(strings.TrimLeft(input[end:], " \t"), ";")

	return specs, strings.Repeat("\n", strings.Count(input[:end], "\n")) + rest
}

// imported returns the names that import lines define, guessing a path's last element.
func imported(specs []string) (names []string) {
	for _, spec := range specs {
		fields := strings.Fields(spec)
		if len(fields) == 3 {
			names = append(names, fields[1])
			continue
		}
		path, _ := strconv.Unquote(fields[1])
		names = append(names, path[strings.LastIndex(path, "/")+1:])
	}

	return names
}

// rewrite passes the snippet's last value to nexusEmit, marks its variables as used, and returns
// the names of the packages it needs.
func rewrite(code string, noValue bool) (body string, unresolved map[string]bool, err error) {
	files := token.NewFileSet()
	const header = "package p; func _() {"
	source := header + code + "\n}"
	file, err := parser.ParseFile(files, "tinker", source, 0)
	if err != nil {
		return "", nil, fmt.Errorf("%s", strings.Replace(err.Error(), "tinker:1:", "tinker:1 near column ", 1))
	}
	if len(file.Decls) != 1 {
		return "", nil, fmt.Errorf("tinker: a snippet is the body of a function, so it can't declare functions with a name")
	}
	block := file.Decls[0].(*ast.FuncDecl).Body
	offset := func(pos token.Pos) int { return files.Position(pos).Offset - len(header) }

	unresolved = map[string]bool{}
	missing := map[*ast.Ident]bool{}
	for _, ident := range file.Unresolved {
		missing[ident] = true
	}
	ast.Inspect(block, func(node ast.Node) bool {
		if selector, ok := node.(*ast.SelectorExpr); ok {
			if ident, ok := selector.X.(*ast.Ident); ok && missing[ident] {
				unresolved[ident.Name] = true
			}
		}

		return true
	})
	for _, given := range []string{"ctx", "app"} {
		delete(unresolved, given)
	}

	var declared, last []string
	for index, statement := range block.List {
		var names []string
		switch statement := statement.(type) {
		case *ast.AssignStmt:
			if statement.Tok == token.DEFINE {
				for _, left := range statement.Lhs {
					names = append(names, left.(*ast.Ident).Name)
				}
			}
		case *ast.DeclStmt:
			if declaration, ok := statement.Decl.(*ast.GenDecl); ok && declaration.Tok == token.VAR {
				for _, spec := range declaration.Specs {
					for _, name := range spec.(*ast.ValueSpec).Names {
						names = append(names, name.Name)
					}
				}
			}
		}
		for _, name := range names {
			if name == "_" {
				continue
			}
			declared = append(declared, name)
			if index == len(block.List)-1 {
				last = append(last, name)
			}
		}
	}

	var tail strings.Builder
	for _, name := range declared {
		fmt.Fprintf(&tail, "_ = %s; ", name)
	}
	var final *ast.ExprStmt
	if len(block.List) > 0 && !noValue {
		final, _ = block.List[len(block.List)-1].(*ast.ExprStmt)
	}
	if final == nil {
		fmt.Fprintf(&tail, "return nexusEmit(%s)", strings.Join(last, ", "))
		if count := len(block.List); count > 0 {
			if _, returns := block.List[count-1].(*ast.ReturnStmt); returns {
				return code, unresolved, nil
			}
		}

		return code + "\n" + tail.String(), unresolved, nil
	}

	start, end := offset(final.Pos()), offset(final.End())
	marks := strings.TrimSuffix(tail.String(), " ")

	return code[:start] + marks + "return nexusEmit(" + code[start:end] + ")" + code[end:], unresolved, nil
}

// findPackages finds an import for each name: the project's own packages first, then Laravel's,
// then those of the standard library.
func findPackages(names map[string]bool) (imports []string, err error) {
	if len(names) == 0 {
		return nil, nil
	}

	paths := map[string]string{}
	for _, pattern := range []string{"./...", "go.laravel.com/...", "std"} {
		list := exec.Command("go", "list", "-e", "-f", "{{.Name}} {{.ImportPath}}", pattern)
		var problems bytes.Buffer
		list.Stderr = &problems
		output, err := list.Output()
		if err != nil {
			return nil, fmt.Errorf("%s%w", problems.String(), err)
		}

		// The shortest path wins, as with `slog` in log/slog and one deep inside a project...
		lines := strings.Split(strings.TrimSpace(string(output)), "\n")
		sort.SliceStable(lines, func(a, b int) bool { return len(lines[a]) < len(lines[b]) })
		for _, line := range lines {
			name, path, ok := strings.Cut(strings.TrimSpace(line), " ")
			internal := pattern != "./..." && strings.Contains("/"+path+"/", "/internal/")
			if _, taken := paths[name]; ok && names[name] && !taken && !internal && !strings.HasPrefix(path, "vendor/") {
				paths[name] = path
			}
		}
		if len(paths) == len(names) {
			break
		}
	}

	for name, path := range paths {
		imports = append(imports, "import "+name+" "+strconv.Quote(path))
	}
	sort.Strings(imports)

	return imports, nil
}
