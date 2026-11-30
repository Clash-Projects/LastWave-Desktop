import MarkdownIt from 'markdown-it';

// Third-party READMEs must not inject HTML. Retain the parser's default URL
// validation as well, so executable links cannot reach the rendered output.
const markdown = new MarkdownIt({ html: false });

markdown.renderer.rules.link_open = (tokens, index, options, _env, renderer) => {
  tokens[index].attrSet('target', '_blank');
  tokens[index].attrSet('rel', 'noopener noreferrer');
  return renderer.renderToken(tokens, index, options);
};

export function renderPluginReadme(text: string): string {
  return markdown.render(text);
}
