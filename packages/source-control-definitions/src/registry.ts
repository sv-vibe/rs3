import { makeSourceControlDefinitionRegistry } from "@rs3/source-control-core/shared/definition";
import * as GitLab from "@rs3/source-control-gitlab/shared/definition";

export const builtInSourceControlDefinitions = makeSourceControlDefinitionRegistry([
  GitLab.definition,
]);
