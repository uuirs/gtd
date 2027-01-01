class Gtd < Formula
  desc "Local task handoffs for people and AI agents"
  homepage "https://github.com/uuirs/gtd"
  url "https://github.com/uuirs/gtd.git",
      revision: "ad6a5873d21fc506c502b1dc1cde3ac35f225711"
  version "0.1.0"
  license "MIT"

  depends_on "rust" => :build

  on_macos do
    depends_on arch: :arm64
  end

  def install
    system "cargo", "install", *std_cargo_args
  end

  test do
    ENV["GTD_ROOT"] = testpath/"workspace"
    assert_equal "gtd #{version}", shell_output("#{bin}/gtd --version").strip
    mkdir "demo" do
      system bin/"gtd", "init", "--dir"
      system bin/"gtd", "ask", "Check handoff"
      assert_match "Check handoff", shell_output("#{bin}/gtd search handoff")
    end
  end
end
