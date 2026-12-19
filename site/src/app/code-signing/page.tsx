import type { Metadata } from "next";
import { Container } from "@/components/shared/container";

export const metadata: Metadata = {
  title: "Code signing policy",
  description: "How Nitebox releases for Windows are built and signed.",
};

export default function CodeSigningPage() {
  return (
    <Container className="py-16 sm:py-24">
      <article className="prose prose-invert prose-lg mx-auto max-w-3xl prose-headings:font-semibold prose-h2:text-ember-hi prose-a:text-ember-hi prose-li:my-1.5">
        <h1>Code signing policy</h1>
        <p>
          Free code signing provided by <a href="https://about.signpath.io/">SignPath.io</a>,
          certificate by <a href="https://signpath.org/">SignPath Foundation</a>.
        </p>

        <h2>What is signed</h2>
        <p>
          The Windows app (<code>nitebox.exe</code>) and its installer (<code>Nitebox-Setup-*.exe</code>).
          They are built from the public source on <a href="https://github.com/howdydev/nitebox">GitHub</a> by
          GitHub Actions, and only builds of tagged releases are signed. Third-party files that ship with the
          app, such as <code>libmpv-2.dll</code>, keep their own signatures or none.
        </p>

        <h2>Team</h2>
        <ul>
          <li>Committers and reviewers: <a href="https://github.com/howdydev">howdydev</a></li>
          <li>Approvers: <a href="https://github.com/howdydev">howdydev</a></li>
        </ul>
        <p>Every signing request is approved by hand. Changes from other people are reviewed before they are merged.</p>

        <h2>Privacy</h2>
        <p>
          This program will not transfer any information to other networked systems unless specifically
          requested by the user or the person installing or operating it. See the{" "}
          <a href="/privacy/">privacy page</a> for the optional services you can turn on.
        </p>
      </article>
    </Container>
  );
}
